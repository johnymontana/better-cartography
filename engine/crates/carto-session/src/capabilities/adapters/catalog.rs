//! The catalog rows (#51, ADR 0014): each handler adapts its arguments to
//! one `Session` catalog call. Search, describe and preview are inspections
//! over the bundled descriptors; none reaches the network or commits.
//! `catalog.acquisition.run` (#336) runs a reviewed plan as one import job
//! (`Session::run_acquisition`, inline: the engine lock is held across the
//! download, as `terrain.layer_url.import` holds it; Stop and
//! `Engine.cancel_job` cancel it through the registry).

use carto_catalog::{AreaKind, AreaRule, FeatureBinding, GeographicBounds, PlanRequest};

use super::super::registry::{Arguments, Handler, Reply, result_json};
use crate::invoke::Outcome;
use crate::{
    AcquisitionFailure, AcquisitionOptions, AcquisitionPlan, Bbox, CatalogSearchRequest, Session,
    SessionError, Started,
};

/// The `area` and `view_extent` arguments as an [`AreaKind`]: `view_extent`
/// is required with `current_view` and refused without it.
pub(super) fn area_kind(
    a: &mut Arguments,
    area: Option<String>,
) -> Result<Option<AreaKind>, SessionError> {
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
    let id = if crate::catalog_service::contains_firms_key(id) {
        "[private location]"
    } else {
        id
    };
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
        filters: a.opt("filters")?.unwrap_or_default(),
        cursor: a.opt_str("cursor")?,
        text,
        area,
        limit,
        offset,
    })?;
    let summary = format!(
        "{} of {} cached dataset(s), descriptors cached {}",
        page.hits.len(),
        page.total,
        page.cached_on
    );
    Ok(Reply::value(result_json(&page)?, summary))
}

fn terrain(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let bounds: Option<GeographicBounds> = a.opt("bounds")?;
    let options = s.catalog_terrain_options(carto_catalog::TerrainOptionsRequest {
        area: bounds.map_or(AreaKind::MapExtent, |bounds| AreaKind::TypedBounds {
            bounds,
        }),
        max_download_bytes: a.opt_u64("max_download_bytes")?,
        zoom: a.opt("zoom")?,
        bare_earth: a.opt_bool("bare_earth")?.unwrap_or(false),
        require_known_datum: a.opt_bool("require_known_datum")?.unwrap_or(false),
    })?;
    let summary = match &options.recommended_dataset_id {
        Some(id) => format!("Review {id} within the estimated budget. Nothing downloaded."),
        None => {
            "No eligible global terrain source for the requested constraints. Nothing downloaded."
                .to_string()
        }
    };
    Ok(Reply::value(result_json(&options)?, summary))
}

fn registry(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = a.str("dataset_id")?;
    if carto_catalog::Catalog::bundled().describe(&id).is_none() {
        return Ok(unknown_dataset(&id));
    }
    let report = s.catalog_registry_status(&id)?;
    Ok(Reply::value(
        result_json(&report)?,
        format!(
            "Cached source health for {id}, registry version {}",
            report.active.version
        ),
    ))
}

fn transfer(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let status = s.catalog_transfer_status(&a.str("plan_id")?)?;
    let summary = if status.delivery.is_some() {
        "Matching committed layer verified"
    } else if status.can_resume {
        "Paused transfer, review Resume in Catalog"
    } else {
        "No matching verified delivery"
    };
    Ok(Reply::value(result_json(&status)?, summary.to_owned()))
}

fn acs(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let request = a
        .json("request")
        .and_then(|v| serde_json::from_value(v).ok())
        .ok_or_else(|| {
            a.refuse(
                "request",
                "format",
                "Choose an ACS estimate and Census boundary without a key or data rows.".into(),
            )
        })?;
    let status = s.catalog_acs_describe(request).map_err(|_| {
        a.refuse(
            "request",
            "incompatible",
            "Use a listed ACS estimate and compatible 2024 Census cartographic boundaries.".into(),
        )
    })?;
    Ok(Reply::value(result_json(&status)?, status.next))
}

fn census(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let request = a
        .json("request")
        .and_then(|v| serde_json::from_value(v).ok())
        .ok_or_else(|| {
            a.refuse(
                "request",
                "format",
                "Expected a Census level, vintage and product, plus optional table metadata."
                    .into(),
            )
        })?;
    let review = s.catalog_census_review(request)?;
    Ok(Reply::value(result_json(&review)?, review.statistics))
}

fn osm(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let review = s.catalog_osm(a.opt("request")?.unwrap_or_default())?;
    let summary = review.blocker.clone().unwrap_or_else(|| {
        format!(
            "OpenStreetMap · {} cached regions. Review the entire extract before Add.",
            review.total_regions
        )
    });
    Ok(Reply::value(result_json(&review)?, summary))
}

fn firms(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let dataset = a.str("dataset_id")?;
    let layer = a.opt_str("layer_id")?;
    let report = s.catalog_firms(&dataset, layer.as_deref())?;
    Ok(Reply::value(
        result_json(&report)?,
        format!("FIRMS · {:?} · {}", report.freshness, report.warning),
    ))
}

fn lookouts(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let layer_id = a.opt_str("layer_id")?;
    let inventory = s.catalog_lookout_inventory(layer_id.as_deref())?;
    let summary = format!(
        "{} accepted GNIS candidates, {} rejected",
        inventory.accepted_rows, inventory.rejected_rows
    );
    Ok(Reply::value(result_json(&inventory)?, summary))
}

fn describe(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = a.str("dataset_id")?;
    if s.catalog().describe(&id).is_none() {
        return Ok(unknown_dataset(&id));
    }
    let descriptor = s.catalog_describe(&id)?;
    // Untrusted service metadata belongs in the fenced result only.
    let summary = format!("Dataset {}", descriptor.id);
    Ok(Reply::value(result_json(&descriptor)?, summary))
}

fn preview(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let dataset_id = a.str("dataset_id")?;
    let area = a.str("area")?;
    let area_rule = match a.opt_str("area_rule")?.as_deref() {
        Some("clip") => AreaRule::Clip,
        _ => AreaRule::Intersect,
    };
    let clip = a.opt_bool("clip")?.unwrap_or(true);
    let layer_name = a.opt_str("layer_name")?;
    let zoom = match a.opt_u64("zoom")? {
        Some(z) => Some(
            u8::try_from(z)
                .map_err(|_| a.refuse("zoom", "range", format!("zoom {z} is not a tile zoom")))?,
        ),
        None => None,
    };
    let mut service_options = imagery_options(a)?;
    if let Some(options) = a.opt::<carto_catalog::OvertureOptions>("overture")? {
        service_options
            .get_or_insert_with(Default::default)
            .overture = Some(options);
    }
    if let Some(water) = a.opt("water")? {
        service_options.get_or_insert_default().water = Some(water);
    }
    // WMS/WMTS options (#348), as catalog.schema.json's OgcImageryRequest.
    let ogc_imagery: Option<carto_catalog::OgcImageryRequest> = a.opt("ogc_imagery")?;
    // Last, so that every argument is read before an area argument is refused.
    let area = plan_area_kind(a, area)?;
    if s.catalog().describe(&dataset_id).is_none() {
        return Ok(unknown_dataset(&dataset_id));
    }
    let plan = s
        .catalog_plan(PlanRequest {
            area_rule,
            dataset_id,
            area,
            clip,
            layer_name,
            credential: carto_catalog::CredentialRef::None,
            zoom,
            service_options,
            ogc_imagery,
        })
        .map_err(area_argument_paths)?;
    // No blockers is not "added": catalog.acquisition.run runs the plan,
    // after asking (policy.download); a provider without a runner in this
    // build answers it `unavailable`.
    let summary = if plan.acquirable {
        format!(
            "Plan for {}: no blockers; nothing was sent. Add it with catalog.acquisition.run \
             and this plan",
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

/// The session refuses an area at its path in the [`PlanRequest`]
/// (`/area/feature`, `/area/bounds`, `/area`); here `area` is a string and
/// its fields are top-level arguments, so each problem is moved to the
/// argument that held it (ADR 0012): `/area/x…` to `/x…`, and the `/area`
/// conflict of a corridor given both line and feature to `/line`.
pub(super) fn area_argument_paths(error: SessionError) -> SessionError {
    match error {
        SessionError::Validation(problems) => SessionError::Validation(
            problems
                .into_iter()
                .map(|mut p| {
                    if p.path == "/area" {
                        p.path = "/line".into();
                    } else if let Some(rest) = p.path.strip_prefix("/area/") {
                        p.path = format!("/{rest}");
                    }
                    p
                })
                .collect(),
        ),
        other => other,
    }
}

/// The STAC imagery arguments (#347) as plan options; `None` when none is
/// given.
fn imagery_options(
    a: &mut Arguments,
) -> Result<Option<carto_catalog::ServiceOptions>, SessionError> {
    let scenes: Option<Vec<String>> = a.opt("scenes")?;
    let priority = a.opt_str("priority")?;
    let max_cloud: Option<f64> = a.opt("max_cloud")?;
    let datetime = a.opt_str("datetime")?;
    let max_scenes = a.opt_u64("max_scenes")?;
    let stretch = a.opt_str("stretch")?;
    let low: Option<f64> = a.opt("stretch_min")?;
    let high: Option<f64> = a.opt("stretch_max")?;
    if scenes.is_none()
        && priority.is_none()
        && max_cloud.is_none()
        && datetime.is_none()
        && max_scenes.is_none()
        && stretch.is_none()
        && low.is_none()
        && high.is_none()
    {
        return Ok(None);
    }
    let stretch = match stretch.as_deref() {
        Some("fixed") => match (low, high) {
            (Some(min), Some(max)) => carto_catalog::DisplayStretch::Fixed { min, max },
            _ => {
                return Err(a.refuse(
                    "stretch_min",
                    "required",
                    "a fixed stretch needs stretch_min and stretch_max".into(),
                ));
            }
        },
        _ => carto_catalog::DisplayStretch::Percentile {
            low: low.unwrap_or(2.0),
            high: high.unwrap_or(98.0),
        },
    };
    Ok(Some(carto_catalog::ServiceOptions {
        water: None,
        survey: None,
        overture: None,
        imagery: Some(carto_catalog::ImageryRequest {
            scenes: scenes.unwrap_or_default(),
            priority: match priority.as_deref() {
                Some("newest") => carto_catalog::ScenePriority::Newest,
                _ => carto_catalog::ScenePriority::LeastCloud,
            },
            max_cloud,
            datetime,
            max_scenes: max_scenes.map(|n| u32::try_from(n).unwrap_or(u32::MAX)),
            stretch,
            selection: None,
        }),
    }))
}

fn run(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let plan_id = a.str("plan_id")?;
    let plan: AcquisitionPlan = a.get("plan")?;
    let request = super::data::job_request(a);
    if let Some(reply) = super::data::retried(s, &request) {
        return Ok(reply);
    }
    if plan_id != plan.plan_id {
        return Ok(Reply::Outcome(Outcome::problem(
            "/plan_id",
            "mismatch",
            "plan_id is not the plan's id; send the plan the caller reviewed",
        )));
    }
    let layer_name = plan.layer_name.clone();
    let started = match s.run_acquisition(plan, request, AcquisitionOptions::default()) {
        Ok(started) => started,
        Err(error) => return run_refusal(error),
    };
    let outcome = match started {
        Started::New(outcome) => outcome,
        Started::Existing(record) => {
            return Ok(Reply::Outcome(super::data::existing(s, &record)));
        }
    };
    let descriptor = s.catalog().describe(&outcome.snapshot.dataset_id);
    let provider = descriptor.map_or(outcome.snapshot.provider_id.as_str(), |d| {
        d.provider_name.as_str()
    });
    let features = outcome
        .snapshot
        .delivered_count
        .map_or_else(|| "an uncounted number of".to_string(), |n| n.to_string());
    let has = |what: &str| outcome.snapshot.transformations.iter().any(|t| t == what);
    let clipped = if has(carto_catalog::CUT_TO_AREA) {
        ", cut to the area"
    } else if has(carto_catalog::KEPT_INTERSECTING_AREA) {
        ", the features intersecting the area"
    } else {
        ""
    };
    let summary = format!(
        "Added “{layer_name}”: {features} features from {provider} {}{clipped}",
        outcome.snapshot.release.id
    );
    let result = serde_json::json!({
        "job_id": outcome.job_id,
        "layer_id": outcome.layer.id,
        "snapshot": outcome.snapshot,
        "duplicate_ids": outcome.duplicate_ids,
        "warnings": [],
    });
    Ok(Reply::Outcome(Outcome::Success {
        revision: s.revision(),
        result,
        summary,
    }))
}

/// A plan `catalog.acquisition.run` refuses, as the contract's outcomes; a
/// failure during the job is the job's diagnostic.
pub(super) fn run_refusal(error: SessionError) -> Result<Reply, SessionError> {
    let outcome = match error {
        SessionError::Acquisition(AcquisitionFailure::StalePlan { expected, actual }) => {
            Outcome::problem(
                "/plan/area/frozen_at_revision",
                "stale",
                format!("document changed: plan frozen at {expected}, now {actual}; plan again"),
            )
        }
        SessionError::Acquisition(AcquisitionFailure::NotAcquirable { blockers }) => {
            let reasons: Vec<String> = blockers.iter().map(|b| b.reason()).collect();
            Outcome::problem(
                "/plan",
                "blocked",
                format!("the plan cannot be acquired: {}", reasons.join("; ")),
            )
        }
        SessionError::Acquisition(AcquisitionFailure::ProviderUnavailable { owner }) => {
            Outcome::Unavailable {
                state: "pending-adapter".into(),
                owner: Some(owner),
                milestone: None,
            }
        }
        other => return Err(other),
    };
    Ok(Reply::Outcome(outcome))
}

fn places(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let query = crate::PlaceQuery {
        text: a.str("text")?,
        offset: a.opt::<usize>("offset")?.unwrap_or_default(),
        ..Default::default()
    };
    let page = s.catalog_place_store().query(&query)?.candidates();
    let summary = format!("{} offline place matches. {}", page.total, page.guidance);
    Ok(Reply::value(result_json(&page)?, summary))
}

fn library(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let scope = a.str("scope")?;
    let text = a.str("text")?;
    let offset = a.opt::<u32>("offset")?.unwrap_or(0);
    let page = s.catalog_library_query(&scope, &text, offset, false)?;
    Ok(Reply::value(
        result_json(&page)?,
        format!(
            "{} of {} saved references. These are not imported layers.",
            page.items.len(),
            page.total
        ),
    ))
}

fn connections(s: &mut Session, _: &mut Arguments) -> Result<Reply, SessionError> {
    let listed = s.catalog_connections();
    let summary = match listed.profiles.len() {
        0 => "No provider connection on this Mac".to_string(),
        n => format!(
            "{n} provider connection(s): {}",
            listed
                .profiles
                .iter()
                .map(|p| p.profile_id.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ),
    };
    Ok(Reply::value(result_json(&listed)?, summary))
}

pub(super) const HANDLERS: &[(&str, Handler)] = &[
    ("catalog.library.query", library),
    ("catalog.place.query", places),
    ("catalog.connection.list", connections),
    ("catalog.dataset.query", query),
    ("catalog.dataset.describe", describe),
    ("catalog.registry.get", registry),
    ("catalog.acs.describe", acs),
    ("catalog.census.describe", census),
    ("catalog.osm.get", osm),
    ("catalog.firms.describe", firms),
    ("catalog.lookout.describe", lookouts),
    ("catalog.terrain.get", terrain),
    ("catalog.transfer.get", transfer),
    ("catalog.acquisition.preview", preview),
    ("catalog.acquisition.run", run),
];

/// `catalog.acquisition.preview`'s area (#778): the map extent and a view
/// snapshot as [`area_kind`] reads them, typed bounds, a route corridor or
/// a selected polygon. Each shape argument is refused (`conflict`) with an
/// area it is not read with; what they hold is checked when the area is
/// frozen.
pub(super) fn plan_area_kind(a: &mut Arguments, area: String) -> Result<AreaKind, SessionError> {
    // Every area argument is read before any is refused.
    let view_extent: Option<Bbox> = a.opt("view_extent")?;
    let bounds: Option<GeographicBounds> = a.opt("bounds")?;
    let line: Option<Vec<[f64; 2]>> = a.opt("line")?;
    let distance_m: Option<f64> = a.opt("distance_m")?;
    let feature: Option<FeatureBinding> = a.opt("feature")?;
    if ["typed_bounds", "route_corridor", "selected_polygon"].contains(&area.as_str())
        && view_extent.is_some()
    {
        return Err(a.refuse(
            "view_extent",
            "conflict",
            "view_extent is only read with area current_view".into(),
        ));
    }
    let reads: &[&str] = match area.as_str() {
        "typed_bounds" => &["bounds"],
        "route_corridor" => &["line", "distance_m", "feature"],
        "selected_polygon" => &["feature"],
        _ => &[],
    };
    for (name, given) in [
        ("bounds", bounds.is_some()),
        ("line", line.is_some()),
        ("distance_m", distance_m.is_some()),
        ("feature", feature.is_some()),
    ] {
        if given && !reads.contains(&name) {
            return Err(a.refuse(
                name,
                "conflict",
                format!("{name} is not read with area {area}"),
            ));
        }
    }
    let required = |a: &mut Arguments, name: &str, what: &str| {
        a.refuse(
            name,
            "required",
            format!("area {area} needs {name}, {what}"),
        )
    };
    match area.as_str() {
        "typed_bounds" => match bounds {
            Some(bounds) => Ok(AreaKind::TypedBounds { bounds }),
            None => Err(required(a, "bounds", "west, south, east, north in degrees")),
        },
        "route_corridor" => {
            let Some(distance_m) = distance_m else {
                return Err(required(a, "distance_m", "the buffer distance in metres"));
            };
            Ok(AreaKind::RouteCorridor {
                line: line.unwrap_or_default(),
                distance_m,
                feature,
            })
        }
        "selected_polygon" => match feature {
            Some(feature) => Ok(AreaKind::SelectedPolygon { feature }),
            None => Err(required(
                a,
                "feature",
                "{layer_id, feature_id} of a polygon",
            )),
        },
        _ => Ok(area_kind(a, Some(area))?.unwrap_or(AreaKind::MapExtent)),
    }
}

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
    const RUN: &str = "catalog.acquisition.run";

    #[test]
    fn catalog_place_query_is_a_redacted_offline_inspection() {
        use carto_testkit::catalog::gazetteer;
        let dir = tempfile::tempdir().unwrap();
        gazetteer::isolated(dir.path(), || {
            let _offline = carto_data::http::NetworkDenied::enter();
            let mut session = Session::new("Place names");
            let store = session.catalog_place_store();
            let inputs: Vec<crate::PlaceExtract> =
                serde_json::from_value(gazetteer::extracts().into()).unwrap();
            let page = store.prepare("empty", &inputs).unwrap();
            store
                .label(&page.version, "gnis:1001", Some("Private wording".into()))
                .unwrap();
            let op = "catalog.place.query";
            let args = json!({"text":"Springfield","offset":0});
            let query: crate::PlaceQuery = serde_json::from_value(args.clone()).unwrap();
            let local = store.query(&query).unwrap();
            let revision = session.revision();
            let plan = session
                .catalog_plan(PlanRequest {
                    area_rule: Default::default(),
                    dataset_id: "overture.places".into(),
                    area: local.hits[0].review_area.clone(),
                    clip: true,
                    layer_name: None,
                    credential: Default::default(),
                    zoom: None,
                    service_options: None,
                    ogc_imagery: None,
                })
                .unwrap();
            assert_eq!(plan.area.kind, local.hits[0].review_area);
            assert!(
                !serde_json::to_string(&plan)
                    .unwrap()
                    .contains("Private wording")
            );
            assert_eq!(session.revision(), revision);
            let result = local.candidates();
            assert_eq!(result.total, 2);
            assert_eq!(result.candidates[0].source_id, "gnis:1001");
            assert!(result.guidance.contains("Ask which"));
            let direct = result_json(&result).unwrap();
            assert!(!direct.to_string().contains("Private wording"));
            assert_inspect_matches(&mut session, op, args.clone(), direct);
            assert_reads_every_argument(&mut session, op, args);
            assert_eq!(rule_for(find(op).unwrap()), Rule::Allow);
            for (id, input) in [
                ("catalog.place.set", json!({"version":page.version})),
                (op, json!({"text":"name","path":"private.txt"})),
                (op, json!({"text":"name","offset":-1})),
            ] {
                assert!(!matches!(
                    session.invoke(InvokeRequest::new(id, input)),
                    Outcome::Success { .. }
                ));
            }
            assert_eq!(
                session
                    .catalog_lookout_inventory(None)
                    .unwrap()
                    .accepted_rows,
                82
            );
        });
    }

    #[test]
    fn catalog_library_query_is_an_offline_inspection() {
        let _offline = carto_data::http::NetworkDenied::enter();
        let mut s = Session::new("Library");
        let version = s
            .catalog_library_query("project", "", 0, true)
            .unwrap()
            .version;
        let edit = carto_catalog::library::LibraryEdit::Save {
            dataset_ids: vec!["overture.places".into()],
        };
        assert!(s.catalog_library_edit("project", &version, edit).unwrap());
        // Saving the project reference commits one undoable edit. Both
        // inspections below must leave the event queue empty.
        assert_eq!(s.take_change_events().len(), 1);
        let page = s
            .catalog_library_query("project", "places", 0, false)
            .unwrap();
        assert_eq!(page.items.len(), 1);
        assert_eq!(page.items[0].dependencies, 0);
        let op = "catalog.library.query";
        assert_inspect_matches(
            &mut s,
            op,
            json!({"scope":"project","text":"places","offset":0}),
            result_json(&page).unwrap(),
        );
        assert_eq!(rule_for(find(op).unwrap()), Rule::Allow);
        assert!(!matches!(
            s.invoke(InvokeRequest::new(op, json!({"scope":"another","text":""}))),
            Outcome::Success { .. }
        ));
        assert!(!matches!(
            s.invoke(InvokeRequest::new("catalog.library.set", json!({}))),
            Outcome::Success { .. }
        ));
    }

    fn problem(outcome: Outcome) -> (String, String) {
        match outcome {
            Outcome::ValidationError { errors: problems } => {
                (problems[0].path.clone(), problems[0].code.clone())
            }
            other => panic!("{}", other.to_json()),
        }
    }

    #[test]
    fn catalog_replay_qualification_is_host_only() {
        let mut s = Session::new("Catalog");
        let result = s.invoke(InvokeRequest::new(
            "catalog.replay.run",
            json!({"rows":1000}),
        ));
        assert!(matches!(result, Outcome::Unavailable { state, .. } if state == "host-only"));
        assert!(s.job_list().is_empty());
    }

    #[test]
    fn catalog_terrain_inspection_preserves_limits_and_redaction() {
        let _offline = carto_data::http::NetworkDenied::enter();
        let mut s = Session::new("Private test project");
        let id = "catalog.terrain.get";
        assert_eq!(rule_for(find(id).unwrap()), Rule::Allow);
        let bounds = json!({"west":7.52,"south":46.10,"east":7.62,"north":46.22});
        let args = json!({"bounds":bounds,"max_download_bytes":33554432,"zoom":11,"bare_earth":true,"require_known_datum":true});
        let direct = s
            .catalog_terrain_options(carto_catalog::TerrainOptionsRequest {
                area: AreaKind::TypedBounds {
                    bounds: serde_json::from_value(bounds).unwrap(),
                },
                max_download_bytes: Some(33554432),
                zoom: Some(11),
                bare_earth: true,
                require_known_datum: true,
            })
            .unwrap();
        assert!(direct.recommended_dataset_id.is_none());
        assert!(
            direct
                .choices
                .iter()
                .all(|c| !c.eligible && !c.reasons.is_empty())
        );
        let text = serde_json::to_string(&direct).unwrap();
        for secret in [
            "Private test project",
            "https://",
            "s3://",
            "profile_id",
            "credential",
            "ETag",
            "source_location",
        ] {
            assert!(!text.contains(secret));
        }
        assert_inspect_matches(&mut s, id, args.clone(), result_json(&direct).unwrap());
        assert!(matches!(
            s.invoke(InvokeRequest::new("catalog.terrain.preview", json!({
                "request":{"dataset_id":"copernicus.glo-30", "area":{"kind":"map_extent"}},
                "max_download_bytes":33554432
            }))),
            Outcome::Unavailable{ref state,..} if state == "host-only"
        ));
        assert_reads_every_argument(&mut s, id, args);
        assert!(s.job_list().is_empty());
    }

    #[test]
    fn catalog_registry_matches_offline_inspection() {
        let _offline = carto_data::http::NetworkDenied::enter();
        let mut s = Session::new("Catalog");
        let id = "overture.buildings";
        let direct = result_json(&s.catalog_registry_status(id).unwrap()).unwrap();
        assert_inspect_matches(
            &mut s,
            "catalog.registry.get",
            json!({"dataset_id":id}),
            direct,
        );
        assert_eq!(rule_for(find("catalog.registry.get").unwrap()), Rule::Allow);
        let (path, code) = problem(s.invoke(InvokeRequest::new(
            "catalog.registry.get",
            json!({"dataset_id":"unknown.product"}),
        )));
        assert_eq!(
            (path.as_str(), code.as_str()),
            ("/dataset_id", "missing_target")
        );
        assert!(!matches!(
            s.invoke(InvokeRequest::new(
                "catalog.registry.apply",
                json!({"dataset_id":id})
            )),
            Outcome::Success { .. }
        ));
    }

    #[test]
    fn catalog_transfer_is_an_inspection_and_retry_is_host_only() {
        let _offline = carto_data::http::NetworkDenied::enter();
        let mut s = Session::new("Transfers");
        let plan_id = "a".repeat(64);
        let status = s.catalog_transfer_status(&plan_id).unwrap();
        let args = json!({"plan_id": plan_id});
        assert_inspect_matches(
            &mut s,
            "catalog.transfer.get",
            args.clone(),
            result_json(&status).unwrap(),
        );
        assert_reads_every_argument(&mut s, "catalog.transfer.get", args);
        assert_eq!(rule_for(find("catalog.transfer.get").unwrap()), Rule::Allow);
        assert_eq!(
            problem(s.invoke(InvokeRequest::new(
                "catalog.transfer.get",
                json!({"plan_id":"../job"})
            )))
            .0,
            "/plan_id"
        );
        let control = s.begin_agent_run(&s.document_id().to_string()).unwrap();
        let refused = s.invoke_agent_controlled(
            &control,
            InvokeRequest::new("catalog.transfer.retry", json!({})),
        );
        assert!(!matches!(refused, Outcome::Success { .. }));
        assert!(s.job_list().is_empty());
    }

    #[test]
    fn catalog_acs_inspection_refuses_secret_fields_and_never_fetches() {
        let _offline = carto_data::http::NetworkDenied::enter();
        let mut s = Session::new("ACS");
        let id = "catalog.acs.describe";
        let args =
            json!({"request":{"boundary_id":"census.county-2024-20m","estimate":"B01003_001E"}});
        let status = s
            .catalog_acs_describe(serde_json::from_value(args["request"].clone()).unwrap())
            .unwrap();
        assert!(!status.connected && status.join.is_none());
        assert_inspect_matches(&mut s, id, args.clone(), result_json(&status).unwrap());
        assert_reads_every_argument(&mut s, id, args.clone());
        assert_eq!(rule_for(find(id).unwrap()), Rule::Allow);
        for field in ["key", "secretfield", "private/token~name"] {
            let mut invalid = args.clone();
            invalid["request"][field] = json!("secret-token");
            let refused = s.invoke(InvokeRequest::new(id, invalid));
            let text = refused.to_json();
            assert!(!text.contains("secret-token"));
            assert!(!text.contains("secretfield") && !text.contains("private"));
            assert_eq!(
                problem(refused),
                ("/request".into(), "unknown_field".into())
            );
        }
        for action in ["catalog.acs.preview", "catalog.acs.apply"] {
            assert!(matches!(
                s.invoke(InvokeRequest::new(action, json!({}))),
                Outcome::Unavailable { ref state, .. } if state == "host-only"
            ));
        }
        assert!(s.job_list().is_empty() && s.list_layers().is_empty());
    }

    #[test]
    fn catalog_census_describe_is_offline_and_rejects_a_vintage_mismatch() {
        let _offline = carto_data::http::NetworkDenied::enter();
        let mut s = Session::new("Census");
        let id = "catalog.census.describe";
        let mut args = json!({"request":{"level":"county","vintage":2025,"product":"20m"}});
        let review = s
            .catalog_census_review(serde_json::from_value(args["request"].clone()).unwrap())
            .unwrap();
        assert_inspect_matches(&mut s, id, args.clone(), result_json(&review).unwrap());
        assert_reads_every_argument(&mut s, id, args.clone());
        assert_eq!(rule_for(find(id).unwrap()), Rule::Allow);
        args["request"]["table"] =
            json!({"level":"county","vintage":2024,"geoid_text_width":5,"has_measure":true});
        let refusal = s.invoke(InvokeRequest::new(id, args.clone()));
        assert!(refusal.to_json().contains("GEOID vintage"));
        assert_eq!(problem(refusal).0, "/request");
        args["request"]["table"]["level"] = json!("https://invalid.example?secret=123");
        assert!(
            !s.invoke(InvokeRequest::new(id, args))
                .to_json()
                .contains("secret")
        );
        assert!(s.job_list().is_empty() && s.list_layers().is_empty());
    }

    #[test]
    fn catalog_osm_is_metadata_only() {
        let _offline = carto_data::http::NetworkDenied::enter();
        let mut s = Session::new("PBF");
        let request = json!({"region":"liechtenstein","budget_bytes":10});
        let direct = s
            .catalog_osm(serde_json::from_value(request.clone()).unwrap())
            .unwrap();
        assert!(direct.blocker.is_some());
        let args = json!({"request":request});
        assert_inspect_matches(
            &mut s,
            "catalog.osm.get",
            args.clone(),
            result_json(&direct).unwrap(),
        );
        assert_reads_every_argument(&mut s, "catalog.osm.get", args);
        assert_eq!(rule_for(find("catalog.osm.get").unwrap()), Rule::Allow);
        let refused = s.invoke(InvokeRequest::new(
            "catalog.osm.get",
            json!({"request":{"files":["/private/local.pbf"]}}),
        ));
        assert!(!matches!(refused, Outcome::Success { .. }));
        let selection = s.invoke(InvokeRequest::new("catalog.osm.pick", json!({})));
        assert!(matches!(selection, Outcome::Unavailable { state, .. } if state == "host-only"));
        assert!(s.job_list().is_empty());
    }

    #[test]
    fn firms_inspection_and_refusal_are_offline() {
        let _offline = carto_data::http::NetworkDenied::enter();
        let mut s = Session::new("FIRMS");
        let id = carto_catalog::firms::TODAY;
        assert_eq!(
            rule_for(find("catalog.firms.describe").unwrap()),
            Rule::Allow
        );
        assert_reads_every_argument(
            &mut s,
            "catalog.firms.describe",
            json!({"dataset_id":id,"layer_id":"missing"}),
        );
        let result = s.invoke(InvokeRequest::new(
            "catalog.firms.describe",
            json!({"dataset_id":id}),
        ));
        assert!(matches!(result, Outcome::Success { .. }));
        let private = format!(
            "{}csv/never-echo/VIIRS_NOAA20_NRT/world/1",
            carto_catalog::firms::ENDPOINT
        );
        for (op, args) in [
            (
                "catalog.firms.describe",
                json!({"dataset_id":id,"layer_id":private}),
            ),
            (
                "catalog.proposal.get",
                json!({"text":format!("Show fires {private}"),"area":"map_extent"}),
            ),
            ("catalog.dataset.query", json!({"text":private})),
            (
                "catalog.dataset.query",
                json!({"text":private.replace("/", "%252F")}),
            ),
            (
                "catalog.dataset.query",
                json!({"text":"MAP_KEY = never-echo"}),
            ),
            ("catalog.dataset.describe", json!({"dataset_id":private})),
            (
                "catalog.acquisition.preview",
                json!({"dataset_id":id, "layer_name":private, "area":"map_extent"}),
            ),
        ] {
            let result = s.invoke(InvokeRequest::new(op, args));
            assert!(!result.is_ok());
            assert!(!result.to_json().contains("never-echo"));
        }
        let denied = s.invoke(InvokeRequest::new(
            "catalog.firms.describe",
            json!({"dataset_id":"world"}),
        ));
        assert!(!matches!(denied, Outcome::Success { .. }));
        assert!(s.job_list().is_empty());
    }

    #[test]
    fn catalog_lookout_describe_matches_the_pinned_inventory() {
        let mut session = Session::new("Montana");
        let direct = session.catalog_lookout_inventory(None).unwrap();
        assert_inspect_matches(
            &mut session,
            "catalog.lookout.describe",
            json!({}),
            result_json(&direct).unwrap(),
        );
    }

    #[test]
    fn catalog_dataset_query_matches_session() {
        let mut s = Session::new("Catalog");
        let direct = s
            .catalog_search(CatalogSearchRequest {
                filters: Default::default(),
                cursor: None,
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
                filters: Default::default(),
                cursor: None,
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
        let mut all = full;
        all["filters"] = json!({"role":"elevation"});
        all["cursor"] = json!("stale");
        assert_reads_every_argument(&mut s, "catalog.dataset.query", all.clone());
        assert_eq!(
            problem(s.invoke(InvokeRequest::new("catalog.dataset.query", all))).0,
            "/cursor"
        );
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

    /// `zoom` reaches the plan of a tiled dataset as the session's own,
    /// and is refused for a dataset without tiles or outside its range.
    /// #778: the preview row passes typed bounds, a corridor (line or
    /// feature, distance) and a polygon with the area rule to
    /// `Session::catalog_plan`, and refuses each shape argument with an
    /// area that does not read it.
    #[test]
    fn catalog_acquisition_preview_passes_area_choices() {
        if carto_data::Database::open_in_memory().is_err() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tetons.geojson");
        std::fs::write(
            &path,
            r#"{"type":"FeatureCollection","features":[
              {"type":"Feature","properties":{},"geometry":{"type":"LineString","coordinates":[[-110.75,43.40],[-110.70,43.50]]}},
              {"type":"Feature","properties":{},"geometry":{"type":"Polygon","coordinates":[[[-110.8,43.55],[-110.7,43.55],[-110.7,43.62],[-110.8,43.55]]]}}]}"#,
        )
        .unwrap();
        let mut s = Session::new("Catalog");
        let layer = s.import_vector(&path, None).unwrap().id.to_string();
        s.take_change_events();
        let feature = |id: i64| carto_catalog::FeatureBinding {
            layer_id: layer.clone(),
            feature_id: id,
            layer_revision: None,
        };
        let bounds = carto_catalog::GeographicBounds {
            west: -110.9,
            south: 43.4,
            east: -110.6,
            north: 43.6,
        };
        let cases = [
            (
                AreaKind::TypedBounds { bounds },
                carto_catalog::AreaRule::Intersect,
                json!({"dataset_id":"overture.places","area":"typed_bounds","bounds":bounds}),
            ),
            (
                AreaKind::RouteCorridor {
                    line: Vec::new(),
                    distance_m: 500.0,
                    feature: Some(feature(0)),
                },
                carto_catalog::AreaRule::Clip,
                json!({"dataset_id":"overture.places","area":"route_corridor","distance_m":500.0,
                       "feature":{"layer_id":layer,"feature_id":0},"area_rule":"clip"}),
            ),
            (
                AreaKind::RouteCorridor {
                    line: vec![[-110.75, 43.40], [-110.70, 43.50]],
                    distance_m: 250.0,
                    feature: None,
                },
                carto_catalog::AreaRule::Intersect,
                json!({"dataset_id":"overture.places","area":"route_corridor","distance_m":250.0,
                       "line":[[-110.75,43.40],[-110.70,43.50]],"area_rule":"intersect"}),
            ),
            (
                AreaKind::SelectedPolygon {
                    feature: feature(1),
                },
                carto_catalog::AreaRule::Intersect,
                json!({"dataset_id":"overture.places","area":"selected_polygon",
                       "feature":{"layer_id":layer,"feature_id":1}}),
            ),
        ];
        for (area, area_rule, args) in cases {
            let direct = s
                .catalog_plan(PlanRequest {
                    area_rule,
                    dataset_id: "overture.places".into(),
                    area,
                    clip: true,
                    layer_name: None,
                    credential: Default::default(),
                    zoom: None,
                    service_options: None,
                    ogc_imagery: None,
                })
                .unwrap();
            assert!(direct.acquirable, "{:?}", direct.blockers);
            assert_inspect_matches(
                &mut s,
                "catalog.acquisition.preview",
                args.clone(),
                result_json(&direct).unwrap(),
            );
        }
        for (args, path, code) in [
            (
                json!({"dataset_id":"overture.places","area":"map_extent","bounds":bounds}),
                "/bounds",
                "conflict",
            ),
            (
                json!({"dataset_id":"overture.places","area":"typed_bounds","distance_m":5.0,"bounds":bounds}),
                "/distance_m",
                "conflict",
            ),
            (
                json!({"dataset_id":"overture.places","area":"selected_polygon","line":[[0,0],[1,1]],
                       "feature":{"layer_id":layer,"feature_id":1}}),
                "/line",
                "conflict",
            ),
            (
                json!({"dataset_id":"overture.places","area":"typed_bounds"}),
                "/bounds",
                "required",
            ),
            (
                json!({"dataset_id":"overture.places","area":"route_corridor","line":[[0,0],[1,1]]}),
                "/distance_m",
                "required",
            ),
            (
                json!({"dataset_id":"overture.places","area":"route_corridor","distance_m":500.0,
                       "feature":{"layer_id":layer,"feature_id":1}}),
                "/feature",
                "type",
            ),
            // The session's refusals sit at the argument that held them
            // (ADR 0012), not at the PlanRequest's /area/… paths.
            (
                json!({"dataset_id":"overture.places","area":"route_corridor","distance_m":500.0,
                       "line":[[0,0],[1,1]],"feature":{"layer_id":layer,"feature_id":0}}),
                "/line",
                "conflict",
            ),
            (
                json!({"dataset_id":"overture.places","area":"route_corridor","distance_m":0.0,
                       "line":[[0,0],[1,1]]}),
                "/distance_m",
                "range",
            ),
            (
                json!({"dataset_id":"overture.places","area":"route_corridor","distance_m":5.0,
                       "line":[[0,0]]}),
                "/line",
                "range",
            ),
            (
                json!({"dataset_id":"overture.places","area":"typed_bounds",
                       "bounds":{"west":0,"south":10,"east":1,"north":5}}),
                "/bounds",
                "range",
            ),
            (
                json!({"dataset_id":"overture.places","area":"selected_polygon",
                       "feature":{"layer_id":"no-such-layer","feature_id":1}}),
                "/feature",
                "missing_target",
            ),
            (
                json!({"dataset_id":"overture.places","area":"selected_polygon",
                       "feature":{"layer_id":layer,"feature_id":1,"layer_revision":9999}}),
                "/feature/layer_revision",
                "stale",
            ),
            (
                json!({"dataset_id":"overture.places","area":"typed_bounds","bounds":bounds,
                       "view_extent":{"min_x":0,"min_y":0,"max_x":1,"max_y":1}}),
                "/view_extent",
                "conflict",
            ),
        ] {
            let outcome = s.invoke(InvokeRequest::new("catalog.acquisition.preview", args));
            assert_eq!(
                problem(outcome),
                (path.to_string(), code.to_string()),
                "{path}"
            );
        }
    }

    #[test]
    fn catalog_acquisition_preview_passes_the_zoom() {
        let mut s = Session::new("Catalog");
        let view = Bbox::new(845_000.0, 5_770_000.0, 860_000.0, 5_785_000.0);
        let direct = s
            .catalog_plan(PlanRequest {
                area_rule: Default::default(),
                dataset_id: "aws.terrain-tiles".into(),
                area: AreaKind::CurrentView { extent: view },
                clip: true,
                layer_name: None,
                credential: Default::default(),
                zoom: Some(12),
                service_options: None,
                ogc_imagery: None,
            })
            .unwrap();
        assert_eq!(direct.zoom, Some(12));
        assert!(direct.acquirable, "{:?}", direct.blockers);
        assert_inspect_matches(
            &mut s,
            "catalog.acquisition.preview",
            json!({"dataset_id":"aws.terrain-tiles","area":"current_view","view_extent":view,"zoom":12}),
            result_json(&direct).unwrap(),
        );
        // Without a zoom the plan uses the dataset's default, z13.
        let Outcome::Success { result, .. } = s.invoke(InvokeRequest::new(
            "catalog.acquisition.preview",
            json!({"dataset_id":"aws.terrain-tiles","area":"current_view","view_extent":view}),
        )) else {
            panic!("default zoom plan")
        };
        assert_eq!(result["zoom"], 13);
        assert_eq!(result["release"]["pinned"], false);
        for args in [
            json!({"dataset_id":"copernicus.glo-30","area":"map_extent","zoom":10}),
            json!({"dataset_id":"aws.terrain-tiles","area":"map_extent","zoom":16}),
        ] {
            let outcome = s.invoke(InvokeRequest::new("catalog.acquisition.preview", args));
            assert!(
                !matches!(outcome, Outcome::Success { .. }),
                "{}",
                outcome.to_json()
            );
        }
    }

    /// The STAC imagery arguments (#347) become the plan's imagery options,
    /// as the direct call with the same options; refused for a dataset they
    /// do not apply to.
    #[test]
    fn catalog_acquisition_preview_passes_stac_imagery() {
        use carto_testkit::catalog::server::FaultServer;
        let server = FaultServer::start();
        let base = crate::stac::tests::serve_api(&server);
        let mut s = Session::new("STAC");
        s.set_crs("EPSG:4326").unwrap();
        let [w, south, e, n] = crate::stac::tests::AREA;
        let view = Bbox::new(w, south, e, n);
        let id = s.catalog_describe_service(&base).unwrap().datasets[0]
            .id
            .clone();
        s.take_change_events();
        let direct = s
            .catalog_plan(PlanRequest {
                area_rule: Default::default(),
                dataset_id: id.clone(),
                area: AreaKind::CurrentView { extent: view },
                clip: true,
                layer_name: None,
                credential: Default::default(),
                zoom: None,
                service_options: Some(carto_catalog::ServiceOptions {
                    water: None,
                    survey: None,
                    overture: None,
                    imagery: Some(carto_catalog::ImageryRequest {
                        scenes: vec!["s2-32632".into(), "partial".into()],
                        priority: carto_catalog::ScenePriority::Newest,
                        max_cloud: Some(20.0),
                        datetime: Some("2026-07-01T00:00:00Z/..".into()),
                        max_scenes: Some(2),
                        stretch: carto_catalog::DisplayStretch::Fixed { min: 0.0, max: 0.3 },
                        selection: None,
                    }),
                }),
                ogc_imagery: None,
            })
            .unwrap();
        let args = json!({"dataset_id": id, "area": "current_view", "view_extent": view,
            "scenes": ["s2-32632", "partial"], "priority": "newest", "max_cloud": 20.0,
            "datetime": "2026-07-01T00:00:00Z/..", "max_scenes": 2, "stretch": "fixed",
            "stretch_min": 0.0, "stretch_max": 0.3});
        assert_inspect_matches(
            &mut s,
            "catalog.acquisition.preview",
            args.clone(),
            result_json(&direct).unwrap(),
        );
        crate::capabilities::conformance::assert_reads_every_argument(
            &mut s,
            "catalog.acquisition.preview",
            json!({"dataset_id": id, "area": "current_view", "view_extent": view,
                "clip": true, "layer_name": "Imagery", "zoom": 1,
                "scenes": ["s2-32632"], "priority": "newest", "max_cloud": 20.0,
                "datetime": "2026-07-01T00:00:00Z/..", "max_scenes": 1, "stretch": "fixed",
                "stretch_min": 0.0, "stretch_max": 0.3, "ogc_imagery": {}, "overture": {},
                "water": {"station_ids": ["USGS-00000001"], "parameter_code": "00060",
                    "start": "2024-05-01", "end": "2024-05-03"},
                "bounds": {"west": 0, "south": 0, "east": 1, "north": 1}, "line": [[0, 0], [1, 1]],
                "distance_m": 500.0, "feature": {"layer_id": "x", "feature_id": 0},
                "area_rule": "intersect"}),
        );
        let outcome = s.invoke(InvokeRequest::new(
            "catalog.acquisition.preview",
            json!({"dataset_id": "copernicus.glo-30", "area": "map_extent", "max_cloud": 5}),
        ));
        assert!(
            !matches!(outcome, Outcome::Success { .. }),
            "{}",
            outcome.to_json()
        );
    }

    /// `ogc_imagery` reaches a WMS layer's plan as the session's own, and a
    /// bad option is refused.
    #[test]
    fn catalog_acquisition_preview_passes_ogc_imagery() {
        use crate::catalog_imagery::tests::{planned_session, request, wms_description};
        let (mut s, id) = planned_session(
            "EPSG:2056",
            Bbox::new(2_600_000.0, 1_199_000.0, 2_602_000.0, 1_200_000.0),
            wms_description("https://maps.example.org/wms", "1.3.0"),
            "fx:relief",
            false,
        );
        let options = carto_catalog::OgcImageryRequest {
            resolution: Some(10.0),
            ..Default::default()
        };
        let direct = s.catalog_plan(request(&id, Some(options))).unwrap();
        assert_eq!(
            direct.ogc_imagery.as_ref().unwrap().requested_resolution,
            10.0
        );
        let args = json!({"dataset_id":id,"area":"map_extent","ogc_imagery":{"resolution":10.0}});
        s.take_change_events();
        assert_inspect_matches(
            &mut s,
            "catalog.acquisition.preview",
            args,
            result_json(&direct).unwrap(),
        );
        let outcome = s.invoke(InvokeRequest::new(
            "catalog.acquisition.preview",
            json!({"dataset_id":id,"area":"map_extent","ogc_imagery":{"format":"image/tiff"}}),
        ));
        assert!(
            !matches!(outcome, Outcome::Success { .. }),
            "{}",
            outcome.to_json()
        );
    }

    #[test]
    fn water_preview_requires_confirmed_station_ids() {
        let mut s = Session::new("Water");
        let request = json!({"dataset_id":"usgs-water.continuous","area":"typed_bounds","bounds":{"west":-105.18,"south":40.05,"east":-105.17,"north":40.06},"water":{"station_ids":["USGS-00000001"],"parameter_code":"00060","start":"2024-05-01","end":"2024-05-03"}});
        let result = s.invoke(InvokeRequest::new("catalog.acquisition.preview", request));
        let Outcome::Success { result, .. } = result else {
            panic!("water review failed")
        };
        assert_eq!(result["acquirable"], false);
        assert_eq!(
            result["water"]["collections"][20],
            "coordinate-accuracy-codes"
        );
        assert!(s.job_list().is_empty() && s.list_layers().is_empty());
    }

    #[test]
    fn overture_district_preview_matches_the_offline_plan_and_redacts_bad_fields() {
        let fixture: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../../../testdata/overture-district.json"
        ))
        .unwrap();
        let mut s = Session::new("District");
        let request = &fixture["request"];
        let direct = s
            .catalog_plan(serde_json::from_value(request.clone()).unwrap())
            .unwrap();
        let id = "catalog.acquisition.preview";
        let mut arguments = json!({"dataset_id":request["dataset_id"],"area":"typed_bounds",
            "bounds":request["area"]["bounds"],"overture":request["service_options"]["overture"]});
        assert_inspect_matches(&mut s, id, arguments.clone(), result_json(&direct).unwrap());
        arguments["overture"]["fields"] = json!([fixture["invalid_field"]]);
        let outcome = s.invoke(InvokeRequest::new(id, arguments));
        assert!(!matches!(outcome, Outcome::Success { .. }));
        assert!(!outcome.to_json().contains("not-a-field"));
        assert!(s.job_list().is_empty());
    }

    #[test]
    fn catalog_acquisition_preview_matches_session_and_freezes_the_view() {
        let mut s = Session::new("Catalog");
        let view = Bbox::new(800_000.0, 5_700_000.0, 900_000.0, 5_800_000.0);
        let request = PlanRequest {
            area_rule: Default::default(),
            dataset_id: "overture.buildings".into(),
            area: AreaKind::CurrentView { extent: view },
            clip: false,
            layer_name: Some("Footprints".into()),
            credential: Default::default(),
            zoom: None,
            service_options: None,
            ogc_imagery: None,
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
        // Every argument is read, zoom included (a tiled dataset's), the
        // STAC imagery arguments (#347), ogc_imagery (#348) and the area
        // choices (#778): refused for this dataset and area, but read (catalog_acquisition_preview_passes_stac_imagery
        // and catalog_acquisition_preview_passes_ogc_imagery cover their use).
        let tiled = json!({"dataset_id":"aws.terrain-tiles","area":"current_view","view_extent":view,"clip":false,"layer_name":"Relief","zoom":10,
            "scenes":["a"],"priority":"newest","max_cloud":10.0,"datetime":"2026-07-01T00:00:00Z/..",
            "max_scenes":1,"stretch":"fixed","stretch_min":0.0,"stretch_max":0.3,"ogc_imagery":{},"overture":{},"water":{"station_ids":["USGS-00000001"],"parameter_code":"00060","start":"2024-05-01","end":"2024-05-03"},
            "bounds":{"west":0,"south":0,"east":1,"north":1},"line":[[0,0],[1,1]],"distance_m":500.0,
            "feature":{"layer_id":"x","feature_id":0},"area_rule":"clip"});
        assert_reads_every_argument(&mut s, "catalog.acquisition.preview", tiled);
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

    /// A lon/lat document with a layer, planning from the loopback fixture
    /// pack served on `server`.
    fn fixture_session(
        server: &carto_testkit::catalog::server::FaultServer,
    ) -> (Session, tempfile::TempDir) {
        server.set_resource(
            carto_catalog::FIXTURE_ASSET_PATH,
            carto_testkit::catalog::server::Resource::new(
                carto_testkit::catalog::fixtures::read("vector/places-v1.geojson"),
                "\"v1\"",
                "application/geo+json",
            ),
        );
        let dir = tempfile::tempdir().unwrap();
        let local = dir.path().join("square.geojson");
        std::fs::write(
            &local,
            r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{},
            "geometry":{"type":"Polygon","coordinates":[[[9,49],[11,49],[11,51],[9,51],[9,49]]]}}]}"#,
        )
        .unwrap();
        let mut s = Session::new("Catalog");
        s.set_crs("EPSG:4326").unwrap();
        s.import_vector(&local, None).unwrap();
        s.set_catalog_fixture_base_url(Some(&server.base_url()))
            .unwrap();
        s.take_change_events();
        (s, dir)
    }

    fn fixture_plan(s: &mut Session) -> Value {
        let Outcome::Success { result, .. } = s.invoke(InvokeRequest::new(
            "catalog.acquisition.preview",
            json!({"dataset_id":"fixture.places","area":"current_view",
                   "view_extent":{"min_x":10.0,"min_y":50.0,"max_x":10.1,"max_y":50.08}}),
        )) else {
            panic!("a fixture plan")
        };
        result
    }

    #[test]
    fn catalog_acquisition_run_matches_session() {
        let server = carto_testkit::catalog::server::FaultServer::start();
        let (mut direct, _d) = fixture_session(&server);
        let (mut s, _e) = fixture_session(&server);
        let plan = fixture_plan(&mut s);
        let typed: crate::AcquisitionPlan = serde_json::from_value(plan.clone()).unwrap();
        let mut direct_plan = typed.clone();
        direct_plan.area.frozen_at_revision = direct.revision();
        let expected = direct
            .run_acquisition(
                direct_plan,
                crate::JobRequest::default(),
                crate::AcquisitionOptions::default(),
            )
            .unwrap()
            .into_new()
            .unwrap();
        let args = json!({"plan_id": plan["plan_id"], "plan": plan});
        let before = s.revision();
        let outcome = crate::capabilities::conformance::invoke_approved(
            &mut s,
            InvokeRequest::new(RUN, args.clone()).with_idempotency_key(Some("add-1".into())),
        );
        let Outcome::Success {
            revision,
            result,
            summary,
        } = outcome
        else {
            panic!("{}", outcome.to_json())
        };
        assert_eq!(revision, before + 1, "one commit");
        assert_eq!(
            summary,
            "Added “Fixture Places”: 7 features from Catalog fixture pack v1, the features intersecting the area"
        );
        assert_eq!(result["duplicate_ids"], json!(["E"]));
        assert_eq!(result["warnings"], json!([]));
        let mut snapshot = result["snapshot"].clone();
        let mut expected_snapshot = serde_json::to_value(&expected.snapshot).unwrap();
        // The two documents were planned at their own revisions.
        for v in [&mut snapshot, &mut expected_snapshot] {
            v.as_object_mut().unwrap().remove("plan_id");
            v["requested_area"]
                .as_object_mut()
                .unwrap()
                .remove("frozen_at_revision");
        }
        assert_eq!(snapshot, expected_snapshot);
        let job = s.job_record(result["job_id"].as_str().unwrap()).unwrap();
        assert_eq!(job.state, crate::JobState::Completed);
        assert_eq!(job.result.unwrap()["layer_id"], result["layer_id"]);
        assert_eq!(s.undo_label(), Some("Add “Fixture Places”"));
        assert_eq!(s.take_change_events().len(), 1);
        // A replayed key returns the recorded job, adds nothing and is not
        // refused as stale.
        let requests = server.requests().len();
        let replay = crate::capabilities::conformance::invoke_approved(
            &mut s,
            InvokeRequest::new(RUN, args).with_idempotency_key(Some("add-1".into())),
        );
        let Outcome::Success { result: again, .. } = replay else {
            panic!("{}", replay.to_json())
        };
        assert_eq!(again["job_id"], result["job_id"]);
        assert_eq!(again["existing"], true);
        assert_eq!(server.requests().len(), requests);
        // Refusals, each before any request.
        let mut edited = plan.clone();
        edited["layer_name"] = json!("Renamed");
        let (path, code) = problem(crate::capabilities::conformance::invoke_approved(
            &mut s,
            InvokeRequest::new(RUN, json!({"plan_id": plan["plan_id"], "plan": edited})),
        ));
        assert_eq!((path.as_str(), code.as_str()), ("/plan_id", "mismatch"));
        let (path, code) = problem(crate::capabilities::conformance::invoke_approved(
            &mut s,
            InvokeRequest::new(RUN, json!({"plan_id": "x", "plan": plan})),
        ));
        assert_eq!((path.as_str(), code.as_str()), ("/plan_id", "mismatch"));
        let outcome = crate::capabilities::conformance::invoke_approved(
            &mut s,
            InvokeRequest::new(RUN, json!({"plan_id": plan["plan_id"], "plan": plan})),
        );
        let Outcome::ValidationError { errors } = &outcome else {
            panic!("{}", outcome.to_json())
        };
        assert_eq!(errors[0].path, "/plan/area/frozen_at_revision");
        assert_eq!(errors[0].code, "stale");
        assert!(
            errors[0]
                .message
                .starts_with("document changed: plan frozen at "),
            "{}",
            errors[0].message
        );
        let land = {
            let Outcome::Success { result, .. } = s.invoke(InvokeRequest::new(
                "catalog.acquisition.preview",
                json!({"dataset_id":"overture.land_cover","area":"map_extent"}),
            )) else {
                panic!("land cover")
            };
            result
        };
        let outcome = crate::capabilities::conformance::invoke_approved(
            &mut s,
            InvokeRequest::new(RUN, json!({"plan_id": land["plan_id"], "plan": land})),
        );
        let Outcome::ValidationError { errors } = &outcome else {
            panic!("{}", outcome.to_json())
        };
        assert_eq!(
            (errors[0].path.as_str(), errors[0].code.as_str()),
            ("/plan", "blocked")
        );
        assert!(errors[0].message.contains("licence to check"));
        // A provider whose runner is still to come is unavailable, and
        // nothing is sent. Every bundled provider runs since #339, #340,
        // #352 and #353, so a test provider outside RUNNABLE_PROVIDERS (its
        // tiled stages name the terrain issue) stands in.
        let mut pending = Session::new("Pending");
        pending.set_crs("EPSG:4326").unwrap();
        pending
            .replace_catalog_provider(Box::new(crate::acquisition::PendingProvider::new()))
            .unwrap();
        let glo30 = {
            let Outcome::Success { result, .. } = pending.invoke(InvokeRequest::new(
                "catalog.acquisition.preview",
                json!({"dataset_id": crate::acquisition::PendingProvider::DATASET, "area":"map_extent"}),
            )) else {
                panic!("pending provider")
            };
            result
        };
        let outcome = crate::capabilities::conformance::invoke_approved(
            &mut pending,
            InvokeRequest::new(RUN, json!({"plan_id": glo30["plan_id"], "plan": glo30})),
        );
        assert_eq!(
            outcome,
            Outcome::Unavailable {
                state: "pending-adapter".into(),
                owner: Some("#353".into()),
                milestone: None,
            }
        );
        // The bundled catalog does not hold the fixture dataset.
        let mut bundled = Session::new("Bundled");
        bundled.set_crs("EPSG:4326").unwrap();
        let mut moved: crate::AcquisitionPlan = typed;
        moved.area.frozen_at_revision = bundled.revision();
        moved.plan_id = carto_catalog::plan_id(
            &moved.dataset_id,
            &moved.release.id,
            &moved.area,
            moved.clip,
            &moved.layer_name,
        );
        let (path, code) = problem(crate::capabilities::conformance::invoke_approved(
            &mut bundled,
            InvokeRequest::new(RUN, json!({"plan_id": moved.plan_id, "plan": moved})),
        ));
        assert_eq!(
            (path.as_str(), code.as_str()),
            ("/plan/dataset_id", "missing_target")
        );
        let mut s2 = fixture_session(&server).0;
        let plan2 = fixture_plan(&mut s2);
        assert_reads_every_argument(
            &mut s2,
            RUN,
            json!({"plan_id": plan2["plan_id"], "plan": plan2}),
        );
    }

    /// `invoke_agent_controlled` with approval, as the assistant's run does.
    fn invoke_agent_approved(
        s: &mut Session,
        control: &crate::AgentRunControl,
        request: InvokeRequest,
    ) -> Outcome {
        let outcome = s.invoke_agent_controlled(control, request.clone());
        let Outcome::NeedsApproval { approval_id, .. } = outcome else {
            return outcome;
        };
        s.grant_agent_approval(control, &approval_id).unwrap();
        s.invoke_agent_controlled(
            control,
            InvokeRequest {
                approval_id: Some(approval_id),
                ..request
            },
        )
    }

    #[test]
    fn catalog_acquisition_run_is_available_to_the_assistant_and_honours_stop() {
        let server = carto_testkit::catalog::server::FaultServer::start();
        let (mut s, _d) = fixture_session(&server);
        let before = s.project_json().unwrap();
        let revision = s.revision();
        let document = s.document_id().to_string();
        // Stop arrives while the download request is in flight.
        let control = s.begin_agent_run(&document).unwrap();
        let stopper = control.clone();
        server.on_request(
            carto_catalog::FIXTURE_ASSET_PATH,
            0,
            Box::new(move || {
                stopper.stop();
            }),
        );
        let plan = fixture_plan(&mut s);
        let outcome = invoke_agent_approved(
            &mut s,
            &control,
            InvokeRequest::new(RUN, json!({"plan_id": plan["plan_id"], "plan": plan})),
        );
        assert!(
            matches!(outcome, Outcome::Cancelled { .. }),
            "{}",
            outcome.to_json()
        );
        assert!(
            !server
                .requests_for(carto_catalog::FIXTURE_ASSET_PATH)
                .is_empty()
        );
        assert_eq!(s.revision(), revision);
        assert_eq!(s.project_json().unwrap(), before);
        assert!(s.take_change_events().is_empty());
        let jobs: Vec<_> = s
            .job_list()
            .into_iter()
            .filter(|j| j.operation_id.as_deref() == Some(RUN))
            .collect();
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].state, crate::JobState::Cancelled);
        // A fresh run, not stopped, adds the layer in one step.
        let control = s.begin_agent_run(&document).unwrap();
        let plan = fixture_plan(&mut s);
        let outcome = invoke_agent_approved(
            &mut s,
            &control,
            InvokeRequest::new(RUN, json!({"plan_id": plan["plan_id"], "plan": plan})),
        );
        let Outcome::Success { revision: now, .. } = outcome else {
            panic!("{}", outcome.to_json())
        };
        assert_eq!(now, revision + 1);
        assert_eq!(s.undo_label(), Some("Add “Fixture Places”"));
    }

    #[test]
    fn catalog_acquisition_run_is_a_download_job_the_policy_gates() {
        let row = find(RUN).unwrap();
        assert_eq!(row.kind, crate::capabilities::Kind::Job);
        assert_eq!(row.effect, crate::capabilities::Effect::Download);
        assert!(row.cancellable && row.undoable);
        assert!(row.prerequisites.contains(&Prerequisite::Network));
        assert_eq!(
            rule_for(row),
            Rule::Approve {
                reason_code: "policy.download"
            }
        );
        // Without approval: staged, nothing sent, nothing added.
        let server = carto_testkit::catalog::server::FaultServer::start();
        let (mut s, _d) = fixture_session(&server);
        let plan = fixture_plan(&mut s);
        let before = s.revision();
        let outcome = s.invoke(InvokeRequest::new(
            RUN,
            json!({"plan_id": plan["plan_id"], "plan": plan}),
        ));
        assert!(
            matches!(outcome, Outcome::NeedsApproval { .. }),
            "{}",
            outcome.to_json()
        );
        assert!(server.requests().is_empty());
        assert_eq!(s.revision(), before);
        assert!(
            !s.job_list()
                .iter()
                .any(|j| j.operation_id.as_deref() == Some(RUN))
        );
    }

    /// `catalog.connection.list` is the session's list, names only; the
    /// rows that set or remove a key are host-only and take no key, so the
    /// assistant can neither set, read nor remove one (#338).
    #[test]
    fn catalog_connection_list_matches_session_without_secrets() {
        let secret = "sk-adapter-0123456789";
        let mut s = Session::new("Connections");
        let empty = s.invoke(InvokeRequest::new("catalog.connection.list", json!({})));
        let Outcome::Success {
            result, summary, ..
        } = empty
        else {
            panic!("{}", empty.to_json());
        };
        assert_eq!(result, json!({"profiles": []}));
        assert_eq!(summary, "No provider connection on this Mac");
        let store = std::sync::Arc::new(crate::MemoryCredentialStore::default());
        store
            .set(
                crate::ConnectionProfile {
                    profile_id: "opentopography".into(),
                    provider_profile: "opentopography".into(),
                },
                crate::Secret::new(secret.into()).unwrap(),
            )
            .unwrap();
        s.set_credential_store(Some(store));
        let direct = result_json(&s.catalog_connections()).unwrap();
        assert_eq!(
            direct,
            json!({"profiles":[{"profile_id":"opentopography","provider_profile":"opentopography"}]})
        );
        assert_inspect_matches(&mut s, "catalog.connection.list", json!({}), direct);
        let listed = s.invoke(InvokeRequest::new("catalog.connection.list", json!({})));
        assert!(!listed.to_json().to_string().contains(secret));
        let row = find("catalog.connection.list").unwrap();
        assert_eq!(rule_for(row), Rule::Allow);
        for id in [
            "catalog.connection.set",
            "catalog.connection.remove",
            "catalog.connection.check",
        ] {
            let row = find(id).unwrap();
            assert!(row.arguments.iter().all(|a| !a.name.contains("secret")
                && !a.name.contains("key")
                && !a.name.contains("token")));
            let outcome = s.invoke(InvokeRequest::new(
                id,
                json!({"profile_id":"opentopography","provider_profile":"opentopography"}),
            ));
            assert!(
                matches!(&outcome, Outcome::Unavailable { state, .. } if state == "host-only"),
                "{id}: {}",
                outcome.to_json()
            );
        }
        // Nothing was removed.
        assert_eq!(s.catalog_connections().profiles.len(), 1);
    }
}
