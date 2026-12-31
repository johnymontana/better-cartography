//! The basemap recipe rows (#361): list and preview read
//! [`Session::catalog_recipes`] and [`Session::catalog_recipe_plan`];
//! `catalog.recipe.run` runs [`Session::run_recipe`] inline, as
//! `catalog.acquisition.run` runs its job.

use carto_catalog::{AreaKind, Completeness, RecipePlan, SourceSnapshot};

use super::super::registry::{Arguments, Handler, Reply, result_json};
use super::catalog::{area_kind, run_refusal};
use crate::invoke::Outcome;
use crate::{AcquisitionOptions, RecipePlanRequest, RoleStatus, Session, SessionError, Started};

fn list(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let area = a.opt_str("area")?;
    let area = area_kind(a, area)?.unwrap_or(AreaKind::MapExtent);
    let recipes = s.catalog_recipes(area)?;
    let fits = recipes.iter().filter(|r| r.fits).count();
    let summary = format!(
        "{} bundled basemap recipe(s), {fits} fit(s) this area; nothing was sent",
        recipes.len()
    );
    Ok(Reply::value(result_json(&recipes)?, summary))
}

fn request(a: &mut Arguments) -> Result<RecipePlanRequest, SessionError> {
    let recipe_id = a.str("recipe_id")?;
    let area = a.opt_str("area")?;
    let area = area_kind(a, area)?.unwrap_or(AreaKind::MapExtent);
    let keep_completed = a.opt_bool("keep_completed")?.unwrap_or(false);
    let choices = a
        .opt::<serde_json::Value>("choices")?
        .map(serde_json::from_value)
        .transpose()
        .map_err(|_| {
            a.refuse(
                "choices",
                "type",
                "Use a map of recipe roles to source choices.".into(),
            )
        })?
        .unwrap_or_default();
    Ok(RecipePlanRequest {
        choices,
        recipe_id,
        area,
        keep_completed,
    })
}

fn preview(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let plan = s.catalog_recipe_plan(request(a)?)?;
    let summary = if plan.acquirable {
        let missing = match plan.missing_roles.len() {
            0 => String::new(),
            n => format!(", {n} role(s) missing (kept completed)"),
        };
        format!(
            "Plan for {}: {} role(s){missing}; nothing was sent. Add it with catalog.recipe.run \
             and this plan",
            plan.title,
            plan.roles.len()
        )
    } else if !plan.fits {
        format!(
            "Plan for {}: the area is outside the recipe's coverage; nothing was sent",
            plan.title
        )
    } else {
        let missing: Vec<String> = plan
            .missing_roles
            .iter()
            .map(|m| format!("{}: {}", m.role, m.reason))
            .collect();
        format!(
            "Plan for {}: review missing sources before Add ({}); nothing was sent",
            plan.title,
            missing.join("; ")
        )
    };
    Ok(Reply::value(result_json(&plan)?, summary))
}

// Prepare Offline attaches a local copy to each retained asset. It does
// not change the acquired source, the original digest or the coverage.
fn delivery(value: &serde_json::Value) -> Option<SourceSnapshot> {
    let mut source = SourceSnapshot::from_stored(value).ok()?;
    for asset in &mut source.resolved_assets {
        asset.pinned = None;
    }
    Some(source)
}

/// Only return role evidence, never a job's raw snapshot, saved URLs or
/// arbitrary layer names. A completed job may have been undone since Add.
fn get(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    use serde_json::json;
    let input = request(a)?;
    let job_id = a.opt_str("job_id")?;
    let plan_id = a.opt_str("recipe_plan_id")?;
    let (job_id, plan_id) =
        match (job_id, plan_id) {
            (None, None) => {
                let p = s.catalog_recipe_plan(input)?;
                let roles: Vec<_> = p.roles.iter().map(|role| {
                let plan = role.plan.as_ref();
                let local = role.local.as_ref();
                let descriptor = s.catalog().describe(&role.dataset_id);
                json!({
                    "role":role.role,"required":role.required,"dataset_id":role.dataset_id,
                    "plan_id": plan.map(|p| &p.plan_id).or_else(|| local.map(|l| &l.plan_id)),
                    "local_layer_id":local.map(|l| &l.layer_id),"omitted":role.omitted(),
                    "download_bytes":plan.map(|p| &p.estimates.download_bytes),
                    "credit":descriptor.and_then(|d| d.licence.attribution.as_ref()),
                    "access":descriptor.map(|d| &d.licence.name),
                    "needs_download":plan.is_some() && role.missing.is_none()
                })
            }).collect();
                return Ok(Reply::value(
                    json!({
                        "recipe_id":p.recipe_id,"recipe_plan_id":p.recipe_plan_id,
                        "scale_denominator":p.scale_denominator,"fits":p.fits,
                        "roles":roles,"missing_roles":p.missing_roles,
                        "total_download_bytes":p.total_download_bytes,"acquirable":p.acquirable
                    }),
                    "Preview only. Review downloads and saved layers in Catalog. Nothing was sent.",
                ));
            }
            (Some(job), Some(plan))
                if input.choices.is_empty()
                    && !input.keep_completed
                    && input.area == AreaKind::MapExtent =>
            {
                (job, plan)
            }
            _ => {
                return Err(a.refuse(
                    "job_id",
                    "conflict",
                    "For reconciliation, give only recipe_id, job_id and recipe_plan_id.".into(),
                ));
            }
        };
    let Some(job) = s
        .job_record(&job_id)
        .filter(|j| j.operation_id.as_deref() == Some(crate::RECIPE_OPERATION))
    else {
        return Err(a.refuse("job_id", "missing_target", "No such recipe job.".into()));
    };
    let Some(result) = job.result.as_ref() else {
        return Ok(Reply::value(
            json!({"job_id":job.id,"state":job.state,"complete":false,"offline_ready":false}),
            "There is no verified group for this job.",
        ));
    };
    if result["recipe_plan_id"] != plan_id || result["recipe_id"] != input.recipe_id {
        return Err(a.refuse(
            "recipe_plan_id",
            "mismatch",
            "This job did not run that reviewed recipe plan.".into(),
        ));
    }
    let group = result["group_id"]
        .as_str()
        .and_then(|id| s.existing_layer(id).ok())
        .and_then(|id| s.project.layer(id));
    let children = group
        .and_then(|l| l.children())
        .map(Vec::as_slice)
        .unwrap_or_default();
    let mut complete = job.state == crate::JobState::Completed
        && result["partial"] == false
        && !children.is_empty();
    let mut ready = true;
    let mut roles = Vec::new();
    let mut index = 0;
    for role in result["roles"].as_array().into_iter().flatten() {
        let id = role["layer_id"].as_str();
        let added = role["status"] == "added";
        let recorded = delivery(&role["snapshot"]);
        let verified = added
            && recorded.is_some()
            && children.get(index).is_some_and(|l| {
                if let Some(carto_core::LayerSource::Catalog { snapshot }) = &l.source {
                    id == Some(l.id.to_string().as_str()) && delivery(snapshot) == recorded
                } else {
                    false
                }
            });
        if added {
            index += 1;
        }
        // Older receipts can say partial=false even with a partial terrain layer.
        let covered =
            verified && recorded.is_some_and(|s| s.completeness == Completeness::Complete);
        let offline = covered
            && s.offline_readiness(id)
                .is_ok_and(|r| r.ready && r.layers.len() == 1);
        if role["status"] != "omitted" {
            complete &= covered;
            ready &= offline;
        }
        roles.push(json!({"role":role["role"],"status":role["status"],"plan_id":role["snapshot"]["plan_id"],
            "layer_id":id,"verified":verified,"complete":covered,"offline":offline}));
    }
    complete &= index == children.len();
    Ok(Reply::value(
        json!({"job_id":job.id,"recipe_id":input.recipe_id,"recipe_plan_id":plan_id,
        "group_id":result["group_id"],"state":job.state,"roles":roles,"complete":complete,"offline_ready":complete && ready}),
        "Checked recorded role and layer IDs against the current map.",
    ))
}

fn run(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let recipe_plan_id = a.str("recipe_plan_id")?;
    let plan: RecipePlan = a.get("plan")?;
    let request = super::data::job_request(a);
    if let Some(record) = s.existing_job(&request) {
        let outcome = match (record.state, &record.result) {
            (crate::JobState::Completed, Some(result)) => {
                let mut result = result.clone();
                result["job_id"] = serde_json::Value::String(record.id.to_string());
                result["existing"] = serde_json::Value::Bool(true);
                Outcome::Success {
                    revision: s.revision(),
                    result,
                    summary: format!(
                        "Job {} already completed; nothing was added again",
                        record.id.as_str()
                    ),
                }
            }
            _ => super::data::existing(s, &record),
        };
        return Ok(Reply::Outcome(outcome));
    }
    if recipe_plan_id != plan.recipe_plan_id {
        return Ok(Reply::Outcome(Outcome::problem(
            "/recipe_plan_id",
            "mismatch",
            "recipe_plan_id is not the plan's id; send the plan the caller reviewed",
        )));
    }
    let started = match s.run_recipe(plan, request, AcquisitionOptions::default()) {
        Ok(started) => started,
        Err(error) => return run_refusal(error),
    };
    let outcome = match started {
        Started::New(outcome) => outcome,
        Started::Existing(record) => {
            return Ok(Reply::Outcome(super::data::existing(s, &record)));
        }
    };
    let added = outcome
        .roles
        .iter()
        .filter(|r| r.status == RoleStatus::Added)
        .count();
    let mut summary = format!(
        "Added “{}”: {added} of {} layer(s) in one group",
        outcome.group_name,
        outcome
            .roles
            .iter()
            .filter(|r| r.status != RoleStatus::Omitted)
            .count()
    );
    let missing: Vec<&str> = outcome
        .roles
        .iter()
        .filter(|r| !matches!(r.status, RoleStatus::Added | RoleStatus::Omitted))
        .map(|r| r.role.as_str())
        .collect();
    if !missing.is_empty() {
        summary.push_str(&format!("; not added: {}", missing.join(", ")));
    }
    let result = serde_json::json!({
        "recipe_id": outcome.recipe_id,
        "recipe_plan_id": outcome.recipe_plan_id,
        "job_id": outcome.job_id,
        "group_id": outcome.group_id,
        "group_name": outcome.group_name,
        "partial": outcome.partial,
        "roles": outcome.roles,
        "warnings": [],
    });
    Ok(Reply::Outcome(Outcome::Success {
        revision: s.revision(),
        result,
        summary,
    }))
}

pub(super) const HANDLERS: &[(&str, Handler)] = &[
    ("catalog.recipe.list", list),
    ("catalog.recipe.get", get),
    ("catalog.recipe.preview", preview),
    ("catalog.recipe.run", run),
];

#[cfg(test)]
mod tests {
    use carto_catalog::FIXTURE_RECIPE_ID;
    use carto_testkit::catalog::server::{FaultServer, Resource};
    use serde_json::json;

    use crate::capabilities::conformance::{
        assert_inspect_matches, assert_reads_every_argument, invoke_approved,
    };
    use crate::capabilities::registry::result_json;
    use crate::capabilities::{Effect, Kind, Prerequisite, find};
    use crate::invoke::{InvokeRequest, Outcome};
    use crate::policy::{Rule, rule_for};
    use crate::{AcquisitionOptions, AreaKind, Bbox, JobRequest, RecipePlanRequest, Session};

    const RUN: &str = "catalog.recipe.run";

    /// A lon/lat map viewing the fixture places, the fixture pack (and its
    /// recipe) served on `server`.
    fn session(server: &FaultServer) -> Session {
        server.set_resource(
            carto_catalog::FIXTURE_ASSET_PATH,
            Resource::new(
                carto_testkit::catalog::fixtures::read("vector/places-v1.geojson"),
                "\"v1\"",
                "application/geo+json",
            ),
        );
        let mut s = Session::new("Recipe rows");
        s.set_crs("EPSG:4326").unwrap();
        s.set_view_extent(Bbox::new(10.0, 50.0, 10.1, 50.08))
            .unwrap();
        s.set_catalog_fixture_base_url(Some(&server.base_url()))
            .unwrap();
        s.take_change_events();
        s
    }

    fn preview(s: &mut Session) -> serde_json::Value {
        let outcome = s.invoke(InvokeRequest::new(
            "catalog.recipe.preview",
            json!({"recipe_id": FIXTURE_RECIPE_ID}),
        ));
        let Outcome::Success { result, .. } = outcome else {
            panic!("{}", outcome.to_json())
        };
        result
    }

    #[test]
    fn catalog_recipe_rows_match_session() {
        let server = FaultServer::start();
        let mut s = session(&server);
        let before = s.revision();
        // list
        let direct = s.catalog_recipes(AreaKind::MapExtent).unwrap();
        assert!(direct.iter().any(|r| r.recipe_id == "tetons" && !r.fits));
        assert!(
            direct
                .iter()
                .any(|r| r.recipe_id == FIXTURE_RECIPE_ID && r.fits)
        );
        assert_inspect_matches(
            &mut s,
            "catalog.recipe.list",
            json!({}),
            result_json(&direct).unwrap(),
        );
        assert_reads_every_argument(
            &mut s,
            "catalog.recipe.list",
            json!({"area": "current_view",
                   "view_extent": {"min_x":10.0,"min_y":50.0,"max_x":10.1,"max_y":50.08}}),
        );
        // preview
        let direct = s
            .catalog_recipe_plan(RecipePlanRequest {
                choices: Default::default(),
                recipe_id: FIXTURE_RECIPE_ID.into(),
                area: AreaKind::MapExtent,
                keep_completed: true,
            })
            .unwrap();
        assert_inspect_matches(
            &mut s,
            "catalog.recipe.preview",
            json!({"recipe_id": FIXTURE_RECIPE_ID, "keep_completed": true}),
            result_json(&direct).unwrap(),
        );
        assert_reads_every_argument(
            &mut s,
            "catalog.recipe.preview",
            json!({"recipe_id": FIXTURE_RECIPE_ID, "area": "current_view",
                   "view_extent": {"min_x":10.0,"min_y":50.0,"max_x":10.1,"max_y":50.08},
                   "keep_completed": false, "choices": {}}),
        );
        let outcome = s.invoke(InvokeRequest::new(
            "catalog.recipe.preview",
            json!({"recipe_id": "nowhere"}),
        ));
        let Outcome::ValidationError { errors } = &outcome else {
            panic!("{}", outcome.to_json())
        };
        assert_eq!(
            (errors[0].path.as_str(), errors[0].code.as_str()),
            ("/recipe_id", "missing_target")
        );
        assert_reads_every_argument(
            &mut s,
            "catalog.recipe.get",
            json!({"recipe_id":FIXTURE_RECIPE_ID,"job_id":"x","recipe_plan_id":"z","choices":{},
                   "keep_completed":false,"area":"current_view",
                   "view_extent":{"min_x":10.0,"min_y":50.0,"max_x":10.1,"max_y":50.08}}),
        );
        let Outcome::Success { result, .. } = s.invoke(InvokeRequest::new(
            "catalog.recipe.get",
            json!({"recipe_id":FIXTURE_RECIPE_ID}),
        )) else {
            panic!("preview failed")
        };
        assert_eq!(
            result["roles"][0]["plan_id"],
            direct.roles[0].plan.as_ref().unwrap().plan_id
        );
        assert!(!result.to_string().contains("http"));
        let bad = s.invoke(InvokeRequest::new("catalog.recipe.get", json!({
            "recipe_id":"hiking","choices":{"paths":{"kind":"download","dataset_id":"secret-token"}}})));
        assert!(matches!(bad, Outcome::ValidationError { .. }));
        assert!(!bad.to_json().contains("secret-token"));
        for id in [
            "catalog.recipe.list",
            "catalog.recipe.preview",
            "catalog.recipe.get",
        ] {
            let row = find(id).unwrap();
            assert_eq!(rule_for(row), Rule::Allow, "{id}");
            assert!(!row.prerequisites.contains(&Prerequisite::Network));
        }
        assert_eq!(s.revision(), before);
        assert!(server.requests().is_empty(), "inspections send nothing");

        // run: one commit, one group, as Session::run_recipe adds it.
        let plan = preview(&mut s);
        let mut direct = session(&server);
        let typed: carto_catalog::RecipePlan = serde_json::from_value(plan.clone()).unwrap();
        let expected = direct
            .run_recipe(typed, JobRequest::default(), AcquisitionOptions::default())
            .unwrap()
            .into_new()
            .unwrap();
        let args = json!({"recipe_plan_id": plan["recipe_plan_id"], "plan": plan});
        let outcome = invoke_approved(
            &mut s,
            InvokeRequest::new(RUN, args.clone()).with_idempotency_key(Some("basemap-1".into())),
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
            "Added “Fixture basemap”: 2 of 2 layer(s) in one group"
        );
        assert_eq!(result["group_name"], expected.group_name);
        assert_eq!(result["partial"], false);
        assert_eq!(result["warnings"], json!([]));
        let roles = result["roles"].as_array().unwrap();
        assert_eq!(roles.len(), 2);
        for (got, want) in roles.iter().zip(&expected.roles) {
            assert_eq!(got["role"], want.role.as_str());
            assert_eq!(got["status"], "added");
            assert_eq!(
                got["snapshot"]["dataset_id"],
                want.snapshot.as_ref().unwrap().dataset_id.as_str()
            );
        }
        assert_eq!(s.undo_label(), Some("Add “Fixture basemap”"));
        let job = s.job_record(result["job_id"].as_str().unwrap()).unwrap();
        assert_eq!(job.state, crate::JobState::Completed);
        assert_eq!(job.label, "Adding Fixture basemap");
        let check = json!({"recipe_id":FIXTURE_RECIPE_ID,"job_id":job.id,"recipe_plan_id":plan["recipe_plan_id"]});
        let Outcome::Success {
            result: verified, ..
        } = s.invoke(InvokeRequest::new("catalog.recipe.get", check.clone()))
        else {
            panic!("reconciliation failed")
        };
        assert_eq!(verified["complete"], true);
        assert_eq!(verified["offline_ready"], true);
        assert_eq!(verified["roles"][0]["layer_id"], roles[0]["layer_id"]);
        assert!(!verified.to_string().contains("http"));
        // A replayed key returns the recorded job, adds and sends nothing.
        let requests = server.requests().len();
        let replay = invoke_approved(
            &mut s,
            InvokeRequest::new(RUN, args).with_idempotency_key(Some("basemap-1".into())),
        );
        let Outcome::Success { result: again, .. } = replay else {
            panic!("{}", replay.to_json())
        };
        assert_eq!(again["job_id"], result["job_id"]);
        assert_eq!(again["group_id"], result["group_id"]);
        assert_eq!(again["existing"], true);
        assert_eq!(server.requests().len(), requests);
        assert_eq!(s.revision(), revision);
        // Refusals, before any request: a mismatched id, a stale plan.
        let plan = preview(&mut s);
        let outcome = invoke_approved(
            &mut s,
            InvokeRequest::new(RUN, json!({"recipe_plan_id": "x", "plan": plan})),
        );
        let Outcome::ValidationError { errors } = &outcome else {
            panic!("{}", outcome.to_json())
        };
        assert_eq!(
            (errors[0].path.as_str(), errors[0].code.as_str()),
            ("/recipe_plan_id", "mismatch")
        );
        s.set_view_extent(Bbox::new(10.0, 50.0, 10.1, 50.09))
            .unwrap();
        let outcome = invoke_approved(
            &mut s,
            InvokeRequest::new(
                RUN,
                json!({"recipe_plan_id": plan["recipe_plan_id"], "plan": plan}),
            ),
        );
        let Outcome::ValidationError { errors } = &outcome else {
            panic!("{}", outcome.to_json())
        };
        assert_eq!(
            (errors[0].path.as_str(), errors[0].code.as_str()),
            ("/plan/area/frozen_at_revision", "stale")
        );
        assert_eq!(server.requests().len(), requests);
        let plan = preview(&mut s);
        assert_reads_every_argument(&mut s, RUN, json!({"recipe_plan_id": "x", "plan": plan}));
        s.undo().unwrap(); // view extent
        s.undo().unwrap(); // Add
        let Outcome::Success { result: undone, .. } =
            s.invoke(InvokeRequest::new("catalog.recipe.get", check))
        else {
            panic!("reconciliation failed")
        };
        assert_eq!(undone["complete"], false);
        assert_eq!(undone["offline_ready"], false);
    }

    #[test]
    fn catalog_recipe_run_is_a_download_job_the_policy_gates() {
        let row = find(RUN).unwrap();
        assert_eq!(row.kind, Kind::Job);
        assert_eq!(row.effect, Effect::Download);
        assert!(row.cancellable && row.undoable);
        assert!(row.prerequisites.contains(&Prerequisite::Network));
        assert_eq!(
            rule_for(row),
            Rule::Approve {
                reason_code: "policy.download"
            }
        );
        // Without approval: staged, nothing sent, nothing added.
        let server = FaultServer::start();
        let mut s = session(&server);
        let plan = preview(&mut s);
        let before = s.revision();
        let outcome = s.invoke(InvokeRequest::new(
            RUN,
            json!({"recipe_plan_id": plan["recipe_plan_id"], "plan": plan}),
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
}
