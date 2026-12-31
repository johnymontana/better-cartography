//! Suggested basemap for this map (#361): a bundled recipe
//! (`carto_catalog::BasemapRecipe`) planned as one acquisition plan per
//! role and added as one job and one Undo step, "Add “<group name>”", into a
//! new layer group whose children are in role order (the first is drawn at
//! the bottom).
//!
//! It composes the acquisition's own steps; nothing here downloads,
//! verifies or writes a working copy itself:
//!
//! 1. [`Session::begin_recipe`], short and under the caller's lock: the
//!    recipe plan is checked (its id recomputed, the roles the catalog's
//!    recipe has, the area inside the recipe's coverage, missing roles only
//!    with `keep_completed`, the revision), each runnable role is captured
//!    with [`Session::capture_role`] (every check `begin_acquisition` makes)
//!    and ONE `JobKind::Import` job of `catalog.recipe.run` is registered,
//!    labelled "Adding <group name>". All roles share one cancel flag.
//! 2. [`RecipeSnapshot::prepare`], off the lock: the roles run in order
//!    through [`prepare_role`], each reporting `<role>/<stage>` up to
//!    `<role>/add_layer` (its layer staged for the group). A later
//!    vector role's candidate database is a copy of the previous one
//!    ([`VectorImportSnapshot::chain_onto`]), so the last successful vector
//!    candidate holds every completed vector table; only it is published.
//! 3. [`Session::commit_recipe`], under the lock: `add_group`, the document
//!    checked as at begin (identity, revision equal to the plan's
//!    `frozen_at_revision`, the vector basis), then one History
//!    transaction executes one `AddLayer` of the group with its children
//!    and publishes the candidate database and the terrain assets with it.
//!
//! No History transaction or engine lock spans network or decode work.
//! Cancel at any point publishes nothing, even with `keep_completed`. A
//! failure publishes nothing unless the reviewed plan has `keep_completed`:
//! then the completed roles are published as one step into
//! "<group name> (partial)" and the failed and missing roles are listed in
//! the job's result. Each child carries its own `SourceSnapshot`; the group
//! has none.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use carto_catalog::{
    AreaKind, Blocker, Estimate, MissingRole, RecipeChoice, RecipePlan, RecipePlanRole,
    RecipeSummary, ReusableLayer, SourceSnapshot, Stage,
};
use carto_core::command::{AddLayer, MoveLayer};
use carto_core::{Layer, LayerSource};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{
    AcquisitionFailure, AcquisitionOptions, Basis, PreparedWorking, RUNNABLE_PROVIDERS,
    RoleCapture, RolePrepared, Working, pending_owner, prepare_role, problem,
};
use crate::catalog::Frozen;
use crate::jobs::{JobRequest, JobSpec, JobTicket, Started};
use crate::{JobHandle, JobId, PlanRequest, Session, SessionError};

/// The capability row and job operation id.
pub const RECIPE_OPERATION: &str = "catalog.recipe.run";
/// The job's last stage: the group is added to the map.
pub const RECIPE_ADD_GROUP_STAGE: &str = "add_group";

/// What `catalog.recipe.preview` plans.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RecipePlanRequest {
    /// Per-role choices, keyed by the recipe’s stable role name.
    #[serde(default)]
    pub choices: std::collections::BTreeMap<String, RecipeChoice>,
    pub recipe_id: String,
    pub area: AreaKind,
    /// Publish the completed roles when another fails or is missing
    /// (default `false`: all or nothing).
    #[serde(default)]
    pub keep_completed: bool,
}

/// What became of one role.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum RoleStatus {
    /// Its layer is a child of the published group.
    Added,
    /// Its acquisition failed (`code`, `reason`).
    Failed,
    /// It could not be acquired for this area (missing at plan time).
    Missing,
    /// It did not run: an earlier role failed and nothing was kept.
    NotRun,
    /// Deliberately left off the reviewed plan.
    Omitted,
}

/// One role of a recipe run.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RecipeRoleOutcome {
    pub role: String,
    pub status: RoleStatus,
    pub layer_id: Option<String>,
    /// The role's own source record, as its child layer carries it.
    pub snapshot: Option<SourceSnapshot>,
    pub duplicate_ids: Vec<String>,
    /// `AcquisitionFailure::code()` of a failed role (`error` otherwise).
    pub code: Option<String>,
    pub reason: Option<String>,
}

/// A published recipe.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RecipeOutcome {
    pub recipe_id: String,
    pub recipe_plan_id: String,
    pub job_id: JobId,
    pub group_id: String,
    /// The group's name: the recipe's, with " (partial)" when a role is
    /// missing, failed or delivered with limited coverage.
    pub group_name: String,
    pub partial: bool,
    /// In role order.
    pub roles: Vec<RecipeRoleOutcome>,
}

impl RecipeOutcome {
    /// The job's result: the outcome without its job id.
    fn result_value(&self) -> serde_json::Value {
        serde_json::json!({
            "recipe_id": self.recipe_id,
            "recipe_plan_id": self.recipe_plan_id,
            "group_id": self.group_id,
            "group_name": self.group_name,
            "partial": self.partial,
            "roles": self.roles,
        })
    }
}

/// A registered recipe run, ready to prepare off the lock.
pub struct RecipeSnapshot {
    job: JobHandle,
    plan: RecipePlan,
    cancel: Arc<AtomicBool>,
    publication: Arc<carto_core::command::CommitControl>,
    /// Runnable roles in order, each with its capture.
    roles: Vec<(String, RoleCapture)>,
    options: AcquisitionOptions,
    basis: Basis,
}

impl std::fmt::Debug for RecipeSnapshot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RecipeSnapshot")
            .field("job", self.job.id())
            .field("recipe_plan_id", &self.plan.recipe_plan_id)
            .finish_non_exhaustive()
    }
}

/// Every completed role's private working copy, not yet published.
/// Dropping it publishes nothing, removes the staging and ends the job.
pub struct PreparedRecipe {
    job: JobHandle,
    plan: RecipePlan,
    cancel: Arc<AtomicBool>,
    publication: Arc<carto_core::command::CommitControl>,
    completed: Vec<(String, RolePrepared)>,
    /// Failed roles, by role.
    failed: Vec<RecipeRoleOutcome>,
    basis: Basis,
}

impl std::fmt::Debug for PreparedRecipe {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PreparedRecipe")
            .field("job", self.job.id())
            .field("recipe_plan_id", &self.plan.recipe_plan_id)
            .field(
                "completed",
                &self.completed.iter().map(|(r, _)| r).collect::<Vec<_>>(),
            )
            .finish_non_exhaustive()
    }
}

impl PreparedRecipe {
    pub fn job_id(&self) -> &JobId {
        self.job.id()
    }
}

fn mismatch(path: &str, message: &str) -> SessionError {
    problem(path, "mismatch", message)
}

/// A role's failure as the outcome records it.
fn failed_role(role: &str, error: &SessionError) -> RecipeRoleOutcome {
    let code = match error {
        SessionError::Acquisition(failure) => failure.code(),
        _ => "error",
    };
    RecipeRoleOutcome {
        role: role.into(),
        status: RoleStatus::Failed,
        layer_id: None,
        snapshot: None,
        duplicate_ids: Vec::new(),
        code: Some(code.into()),
        reason: Some(error.to_string()),
    }
}

fn role_outcome(role: &str, status: RoleStatus, reason: Option<String>) -> RecipeRoleOutcome {
    RecipeRoleOutcome {
        role: role.into(),
        status,
        layer_id: None,
        snapshot: None,
        duplicate_ids: Vec::new(),
        code: None,
        reason,
    }
}

fn is_cancel(error: &SessionError) -> bool {
    matches!(
        error,
        SessionError::Cancelled
            | SessionError::Command(carto_core::command::CommandError::Cancelled)
            | SessionError::Terrain(carto_terrain::TerrainReadError::Cancelled)
    )
}

impl Session {
    /// The recipes of this session's catalog, each with whether the area
    /// fits its coverage. Offline; commits nothing.
    pub fn catalog_recipes(&self, area: AreaKind) -> Result<Vec<RecipeSummary>, SessionError> {
        let (bounds, unsupported) = match self.freeze_area(area)? {
            Frozen::Area(area) => (area.bounds, None),
            Frozen::Unsupported { envelope, reason } => (envelope.bounds, Some(reason)),
        };
        Ok(self
            .catalog()
            .recipes()
            .iter()
            .map(|r| r.summary(&bounds, unsupported.as_deref()))
            .collect())
    }

    /// Reuse a top-level layer only when we can move it without disturbing
    /// another group, a lock or an assistant protection. A matching title
    /// is never evidence of matching data or permission.
    fn reusable_role(
        &self,
        p: &carto_catalog::AcquisitionPlan,
        requested: Option<&str>,
        used: &std::collections::BTreeSet<String>,
    ) -> Option<ReusableLayer> {
        self.project.layers.iter().find_map(|layer| {
            let id = layer.id.to_string();
            if used.contains(&id)
                || requested.is_some_and(|wanted| wanted != id)
                || layer.locked
                || layer.assistant_protected
                || layer.derived_result.is_some()
                || !layer.visible
                || layer.children().is_some()
            {
                return None;
            }
            let Some(LayerSource::Catalog { snapshot }) = &layer.source else {
                return None;
            };
            if snapshot["dataset_id"].as_str() != Some(p.dataset_id.as_str()) {
                return None;
            }
            let old = SourceSnapshot::from_stored(snapshot).ok()?;
            if old.release != p.release
                || old.licence != p.licence
                || old.provider_id != p.provider_id
                || old.attribution != p.attribution
                || old.plan_id.len() != 64
                || !old.plan_id.bytes().all(|b| b.is_ascii_hexdigit())
                || (old.provider_id == carto_catalog::OVERTURE_PROVIDER_ID
                    && !old
                        .overture
                        .as_ref()?
                        .options
                        .fields
                        .iter()
                        .map(String::as_str)
                        .eq(self
                            .catalog()
                            .describe(&old.dataset_id)?
                            .columns
                            .iter()
                            .map(|c| c.name.as_str())))
                || (self.catalog().describe(&p.dataset_id)?.elevation.is_none()
                    && p.clip
                        != old
                            .transformations
                            .iter()
                            .any(|t| t == carto_catalog::KEPT_INTERSECTING_AREA))
                || old.requested_detail != p.requested_detail
                || old.completeness != carto_catalog::Completeness::Complete
                || old.requested_area.bounds != p.area.bounds
                || old.requested_area.footprint != p.area.footprint
                || old
                    .transformations
                    .iter()
                    .any(|t| t == carto_catalog::CUT_TO_AREA)
                || old.edition_rights(self.catalog()).viewing != carto_catalog::UseDecision::Allowed
            {
                return None;
            }
            let record = self.layer_readiness(layer);
            if !matches!(record.state, crate::offline::OfflineState::Offline)
                || !record.linked_files.is_empty()
            {
                return None;
            }
            Some(ReusableLayer {
                layer_id: id,
                plan_id: old.plan_id,
                credit: old.attribution,
                licence: old.licence.name,
                offline: true,
            })
        })
    }

    /// The plan of a recipe for `request.area`: one acquisition plan per
    /// role (as `catalog_plan` makes it, over one frozen area), the roles
    /// that cannot be acquired, the job's stages and the total download.
    /// An unknown recipe is refused at `/recipe_id`. Offline; commits
    /// nothing.
    pub fn catalog_recipe_plan(
        &self,
        request: RecipePlanRequest,
    ) -> Result<RecipePlan, SessionError> {
        let _offline = carto_data::http::NetworkDenied::enter();
        let recipe = self
            .catalog()
            .recipe(&request.recipe_id)
            .ok_or_else(|| {
                problem(
                    "/recipe_id",
                    "missing_target",
                    "Unknown recipe. Use a recipe id from catalog.recipe.list.",
                )
            })?
            .clone();
        let (area, unsupported) = match self.freeze_area(request.area.clone())? {
            Frozen::Area(area) => (area, None),
            Frozen::Unsupported { envelope, reason } => (envelope, Some(reason)),
        };
        let fits_reason = recipe.fits_reason(&area.bounds, unsupported.as_deref());
        if request
            .choices
            .keys()
            .any(|key| !recipe.roles.iter().any(|role| &role.role == key))
        {
            return Err(problem(
                "/choices",
                "missing_target",
                "Choose only roles listed by this recipe.",
            ));
        }
        let mut used = std::collections::BTreeSet::new();
        let mut roles = Vec::with_capacity(recipe.roles.len());
        for role in &recipe.roles {
            let choice = request.choices.get(&role.role).cloned();
            if let Some(RecipeChoice::Existing { layer_id }) = &choice
                && layer_id.parse::<carto_core::LayerId>().is_err()
            {
                return Err(problem("/choices", "type", "Choose a saved layer by UUID."));
            }
            let dataset_id = match &choice {
                Some(RecipeChoice::Download { dataset_id })
                    if dataset_id == &role.dataset_id || role.alternatives.contains(dataset_id) =>
                {
                    dataset_id.clone()
                }
                Some(RecipeChoice::Download { .. }) => {
                    return Err(problem(
                        "/choices",
                        "conflict",
                        "Choose the role’s default source or one of its documented alternatives.",
                    ));
                }
                _ => role.dataset_id.clone(),
            };
            let mut plan = match self.catalog().describe(&dataset_id) {
                None => None,
                Some(_) if choice == Some(RecipeChoice::Omit) => None,
                // A group review cannot authorize a connected account or a
                // charge. Check before catalog_plan can attach a saved profile.
                Some(d) if crate::credentials::needed_profile(d).is_some() => {
                    return Err(problem(
                        "/choices",
                        "conflict",
                        "Review sources requiring an account separately in Catalog.",
                    ));
                }
                Some(_) => Some(self.catalog_plan(PlanRequest {
                    area_rule: Default::default(),
                    dataset_id: dataset_id.clone(),
                    area: request.area.clone(),
                    clip: role.clip,
                    layer_name: Some(role.layer_name.clone()),
                    credential: carto_catalog::CredentialRef::None,
                    zoom: role.zoom,
                    service_options: None,
                    ogc_imagery: None,
                })?),
            };
            if let Some(plan) = &plan
                && plan.area != area
            {
                return Err(SessionError::Other(format!(
                    "role {}'s plan froze another area; plan again",
                    role.role
                )));
            }
            let local = match (&choice, &plan) {
                (None, Some(p)) | (Some(RecipeChoice::Existing { .. }), Some(p)) => {
                    let requested = match &choice {
                        Some(RecipeChoice::Existing { layer_id }) => Some(layer_id.as_str()),
                        _ => None,
                    };
                    self.reusable_role(p, requested, &used)
                }
                _ => None,
            };
            let missing = if let Some(existing) = &local {
                used.insert(existing.layer_id.clone());
                plan = None;
                None
            } else if matches!(choice, Some(RecipeChoice::Existing { .. })) {
                plan = None;
                Some("The selected local layer is unavailable or incompatible. Choose a source again.".into())
            } else if choice == Some(RecipeChoice::Omit) {
                plan = None;
                role.required.then(|| {
                    "This role is required. Restore it or choose a compatible alternative.".into()
                })
            } else {
                missing_reason(&dataset_id, plan.as_ref())
            };
            roles.push(RecipePlanRole {
                choice,
                local,
                required: role.required,
                role: role.role.clone(),
                title: role.title.clone(),
                dataset_id,
                plan,
                missing,
            });
        }
        Ok(assemble_plan(
            &recipe,
            area,
            fits_reason.is_none(),
            request.keep_completed,
            roles,
            self.catalog().cached_on(),
        ))
    }

    /// `request` with its idempotency key moved past an ended recipe job,
    /// as [`acquisition_retry_request`](Self::acquisition_retry_request)
    /// does for an acquisition: `<key>#<n>`, the first naming no cancelled
    /// or failed `catalog.recipe.run` job.
    pub fn recipe_retry_request(&self, request: JobRequest) -> JobRequest {
        self.retry_request_for(RECIPE_OPERATION, request)
    }

    /// The retry rule of [`acquisition_retry_request`] and
    /// [`recipe_retry_request`](Self::recipe_retry_request) for jobs of
    /// `operation`.
    ///
    /// [`acquisition_retry_request`]: Self::acquisition_retry_request
    pub(crate) fn retry_request_for(&self, operation: &str, mut request: JobRequest) -> JobRequest {
        let Some(base) = request.idempotency_key.clone() else {
            return request;
        };
        let ended = |key: &str| {
            self.jobs.existing_key(key).is_some_and(|r| {
                r.operation_id.as_deref() == Some(operation)
                    && matches!(
                        r.state,
                        crate::JobState::Cancelled | crate::JobState::Failed
                    )
            })
        };
        let mut key = base.clone();
        let mut n = 1u32;
        while ended(&key) {
            n += 1;
            key = format!("{base}#{n}");
        }
        request.idempotency_key = Some(key);
        request
    }

    /// Check `plan`, capture every runnable role and register the one job;
    /// see the module documentation. A retried idempotency key returns the
    /// recorded job before the plan is checked.
    pub fn begin_recipe(
        &self,
        plan: RecipePlan,
        request: JobRequest,
        options: AcquisitionOptions,
    ) -> Result<Started<RecipeSnapshot>, SessionError> {
        self.begin_recipe_job(plan, request, options, false)
    }

    fn begin_recipe_job(
        &self,
        plan: RecipePlan,
        request: JobRequest,
        options: AcquisitionOptions,
        inline: bool,
    ) -> Result<Started<RecipeSnapshot>, SessionError> {
        if let Some(record) = self.existing_job(&request) {
            return Ok(Started::Existing(record));
        }
        if options.aws_payer.is_some() {
            return Err(SessionError::Other(
                "Requester Pays approval is for a single imagery Add and cannot authorize a recipe."
                    .into(),
            ));
        }
        self.check_recipe_plan(&plan)?;
        let mut captures = Vec::new();
        for role in &plan.roles {
            if role.missing.is_some() {
                continue;
            }
            let Some(role_plan) = &role.plan else {
                continue;
            };
            captures.push((role.role.clone(), self.capture_role(role_plan)?));
        }
        // One flag for the whole job: the terrain role's read token when
        // there is one (Cancel then reaches its decoder too), else a new one.
        let cancel = captures
            .iter()
            .find(|(_, c)| matches!(c.working, Working::Terrain(_)))
            .map(|(_, c)| c.cancel.clone())
            .unwrap_or_else(|| Arc::new(AtomicBool::new(false)));
        for (_, capture) in &mut captures {
            capture.cancel = cancel.clone();
        }
        let flag = cancel.clone();
        // Keep Stop and Close effective until history, layers and data publish together.
        let publication = self.agent_document_control().native_commit_control()?;
        let stop = publication.clone();
        let mut spec = JobSpec::import(RECIPE_OPERATION, request)
            .labelled(format!("Adding {}", plan.group_name))
            .on_cancel(move || {
                stop.stop();
                flag.store(true, Ordering::Release);
            });
        if inline {
            spec = spec.run_inline();
        }
        let job = match self.register_job_with_read_cancellation(spec, &cancel)? {
            JobTicket::New(handle) => handle,
            JobTicket::Existing(record) => return Ok(Started::Existing(record)),
        };
        Ok(Started::New(RecipeSnapshot {
            job,
            plan,
            cancel,
            publication,
            roles: captures,
            options,
            basis: Basis {
                document_id: self.document_id(),
                instance: self.terrain_instance(),
            },
        }))
    }

    /// The checks [`begin_recipe`](Self::begin_recipe) makes before any
    /// role is captured, in order: the id, the recipe's roles, the area and
    /// what is missing, then the revision.
    fn check_recipe_plan(&self, plan: &RecipePlan) -> Result<(), SessionError> {
        if plan.recipe_plan_id != plan.expected_id() {
            return Err(mismatch(
                "/recipe_plan_id",
                "the recipe plan's id does not match its contents; use the plan exactly as \
                 catalog.recipe.preview returned it",
            ));
        }
        let recipe = self.catalog().recipe(&plan.recipe_id).ok_or_else(|| {
            problem(
                "/plan/recipe_id",
                "missing_target",
                format!("no recipe {} in this build", plan.recipe_id),
            )
        })?;
        let same_roles = recipe.version == plan.recipe_version
            && recipe.group_name == plan.group_name
            && recipe.roles.len() == plan.roles.len()
            && recipe.roles.iter().zip(&plan.roles).all(|(r, p)| {
                r.role == p.role
                    && r.required == p.required
                    && (r.dataset_id == p.dataset_id || r.alternatives.contains(&p.dataset_id))
            });
        if !same_roles {
            return Err(mismatch(
                "/plan/roles",
                "the plan's roles are not the recipe's; plan again",
            ));
        }
        // What the plan says about the area and the roles, recomputed.
        let fits = recipe.fits_reason(&plan.area.bounds, None);
        for role in &plan.roles {
            if role.plan.as_ref().is_some_and(|p| p.area != plan.area) {
                return Err(mismatch(
                    "/plan/roles",
                    "every role's plan must carry the recipe plan's area",
                ));
            }
            if role.choice.is_none()
                && role.local.is_none()
                && role.missing != missing_reason(&role.dataset_id, role.plan.as_ref())
            {
                return Err(mismatch(
                    "/plan/missing_roles",
                    "the plan's missing roles differ from its role plans; plan again",
                ));
            }
        }
        if let Some(reason) = fits {
            return Err(AcquisitionFailure::NotAcquirable {
                blockers: vec![Blocker::AreaUnsupported { reason }],
            }
            .into());
        }
        let missing: Vec<&RecipePlanRole> =
            plan.roles.iter().filter(|r| r.missing.is_some()).collect();
        if !missing.is_empty() && !plan.keep_completed {
            let blockers = missing.iter().flat_map(|r| missing_blockers(r)).collect();
            return Err(AcquisitionFailure::NotAcquirable { blockers }.into());
        }
        if missing.len() == plan.roles.len() {
            let blockers = missing.iter().flat_map(|r| missing_blockers(r)).collect();
            return Err(AcquisitionFailure::NotAcquirable { blockers }.into());
        }
        if self.revision() != plan.area.frozen_at_revision {
            return Err(AcquisitionFailure::StalePlan {
                expected: plan.area.frozen_at_revision,
                actual: self.revision(),
            }
            .into());
        }
        let reviewed = self.catalog_recipe_plan(RecipePlanRequest {
            recipe_id: plan.recipe_id.clone(),
            area: plan.area.kind.clone(),
            keep_completed: plan.keep_completed,
            choices: plan
                .roles
                .iter()
                .filter_map(|r| Some((r.role.clone(), r.choice.clone()?)))
                .collect(),
        })?;
        if &reviewed != plan {
            return Err(mismatch(
                "/plan/roles",
                "The reviewed sources, costs or local layers changed. Review the group again.",
            ));
        }
        if !reviewed.acquirable {
            return Err(problem(
                "/plan/missing_roles",
                "conflict",
                "Restore required sources and review at least one available role.",
            ));
        }
        Ok(())
    }

    /// Publish a prepared recipe: `add_group`. Refused, publishing
    /// nothing, when the job was cancelled or the document is not the one
    /// planned at the plan's `frozen_at_revision`; the job ends with the
    /// result `{group_id, group_name, partial, roles}` or the failure.
    pub fn commit_recipe(
        &mut self,
        prepared: PreparedRecipe,
    ) -> Result<RecipeOutcome, SessionError> {
        let PreparedRecipe {
            job,
            plan,
            cancel,
            publication,
            completed,
            failed,
            basis,
        } = prepared;
        let go_on = job.progress(RECIPE_ADD_GROUP_STAGE, 0, None);
        let last_vector = completed.iter().rev().find_map(|(_, r)| match &r.working {
            PreparedWorking::Vector(v) => Some(v),
            PreparedWorking::Terrain(_)
            | PreparedWorking::Raster(_)
            | PreparedWorking::RasterLink(_) => None,
        });
        let checked = if !go_on || cancel.load(Ordering::Acquire) || job.cancel_requested() {
            Err(SessionError::Cancelled)
        } else if basis.document_id != self.document_id()
            || basis.instance != self.terrain_instance()
        {
            Err(SessionError::Other(
                "the document was closed or replaced while the basemap was downloaded; nothing \
                 was added"
                    .into(),
            ))
        } else if self.revision() != plan.area.frozen_at_revision {
            Err(AcquisitionFailure::StalePlan {
                expected: plan.area.frozen_at_revision,
                actual: self.revision(),
            }
            .into())
        } else if last_vector.is_some_and(|v| !v.basis_matches(self)) {
            Err(SessionError::Other(
                "the document's data changed while the basemap was downloaded; nothing was added"
                    .into(),
            ))
        } else {
            // A local source or its eligibility may change independently
            // of the document revision while another role downloads.
            self.check_recipe_plan(&plan)
        };
        if let Err(error) = checked {
            drop(completed);
            return job.finish(Err(error), Vec::new(), None);
        }
        let partial = !failed.is_empty()
            || plan.roles.iter().any(|r| r.missing.is_some())
            || completed
                .iter()
                .any(|(_, r)| r.snapshot.completeness != carto_catalog::Completeness::Complete);
        let group_name = if partial {
            format!("{} (partial)", plan.group_name)
        } else {
            plan.group_name.clone()
        };
        let result = self.publish_group(&plan, &group_name, completed, &publication);
        let outcome = result.map(|(group_id, added)| {
            let roles = plan
                .roles
                .iter()
                .map(|r| {
                    if let Some(added) = added.iter().find(|a| a.role == r.role) {
                        return added.clone();
                    }
                    if let Some(failed) = failed.iter().find(|f| f.role == r.role) {
                        return failed.clone();
                    }
                    let status = if r.omitted() {
                        RoleStatus::Omitted
                    } else {
                        RoleStatus::Missing
                    };
                    role_outcome(&r.role, status, r.missing.clone())
                })
                .collect();
            RecipeOutcome {
                recipe_id: plan.recipe_id.clone(),
                recipe_plan_id: plan.recipe_plan_id.clone(),
                job_id: job.id().clone(),
                group_id,
                group_name,
                partial,
                roles,
            }
        });
        let value = outcome.as_ref().ok().map(RecipeOutcome::result_value);
        job.finish(outcome, Vec::new(), value)
    }

    /// One History transaction: `AddLayer` of the group with every
    /// completed role's layer as a child, in role order, publishing the
    /// last vector candidate's database and the terrain assets with it.
    /// Returns the group id and the added roles' outcomes.
    fn publish_group(
        &mut self,
        plan: &RecipePlan,
        group_name: &str,
        completed: Vec<(String, RolePrepared)>,
        publication: &carto_core::command::CommitControl,
    ) -> Result<(String, Vec<RecipeRoleOutcome>), SessionError> {
        let mut children = Vec::with_capacity(completed.len());
        let mut added = Vec::with_capacity(completed.len());
        let mut database = None;
        let mut staging_path = None;
        let mut assets = None;
        let mut keep_alive: Vec<Box<dyn std::any::Any + Send>> = Vec::new();
        let mut stagings = Vec::new();
        for (role, prepared) in completed {
            let RolePrepared {
                plan: role_plan,
                working,
                snapshot,
                duplicate_ids,
                staging,
                ..
            } = prepared;
            stagings.push(staging);
            let source = LayerSource::Catalog {
                snapshot: serde_json::to_value(&snapshot)?,
            };
            let layer = match working {
                PreparedWorking::Vector(mut vector) => {
                    vector.set_layer_source(source);
                    let (_, db, linked, layer, path) = vector.into_publication();
                    // The last candidate holds every earlier role's table.
                    database = Some((db, linked));
                    staging_path = Some(path);
                    layer
                }
                PreparedWorking::Terrain(terrain) => {
                    let child =
                        terrain.into_group_child(self, &role_plan.layer_name, Some(source))?;
                    assets = Some(child.assets);
                    keep_alive.push(child.keep_alive);
                    child.layer
                }
                // No recipe names a service imagery dataset (#347).
                PreparedWorking::Raster(_) | PreparedWorking::RasterLink(_) => {
                    return Err(SessionError::Other(
                        "a basemap recipe cannot add a service imagery layer in this build".into(),
                    ));
                }
            };
            added.push(RecipeRoleOutcome {
                role,
                status: RoleStatus::Added,
                layer_id: Some(layer.id.to_string()),
                snapshot: Some(snapshot),
                duplicate_ids,
                code: None,
                reason: None,
            });
            children.push(layer);
        }
        // Move compatible originals inside the same history transaction as
        // AddLayer. This preserves layer IDs, styles and local tables. Undo
        // restores their exact previous positions before removing the group.
        let mut moves = Vec::new();
        let mut index = 0;
        for role in &plan.roles {
            if let Some(local) = &role.local {
                let id = self.existing_layer(&local.layer_id)?;
                let layer = self
                    .project
                    .layer(id)
                    .ok_or_else(|| SessionError::LayerNotFound(local.layer_id.clone()))?;
                let Some(LayerSource::Catalog { snapshot }) = &layer.source else {
                    return Err(mismatch(
                        "/plan/roles",
                        "The local layer no longer has a source.",
                    ));
                };
                let snapshot = SourceSnapshot::from_stored(snapshot)
                    .map_err(|_| mismatch("/plan/roles", "Check the saved source again."))?;
                if snapshot.plan_id != local.plan_id || snapshot.dataset_id != role.dataset_id {
                    return Err(mismatch(
                        "/plan/roles",
                        "The local source changed during Add.",
                    ));
                }
                moves.push((id, index));
                added.push(RecipeRoleOutcome {
                    role: role.role.clone(),
                    status: RoleStatus::Added,
                    layer_id: Some(local.layer_id.clone()),
                    snapshot: Some(snapshot),
                    duplicate_ids: vec![],
                    code: None,
                    reason: None,
                });
            }
            if added.iter().any(|a| a.role == role.role) {
                index += 1;
            }
        }
        let group = Layer::group(group_name, children);
        let group_id = group.id;
        let label = format!("Add “{group_name}”");
        let had_assets = assets.is_some();
        let mut link = database.as_ref().map(|_| self.data.publication_slot());
        let slot = &mut self.db;
        let revision = &mut self.data_revision;
        let current_assets = &mut self.terrain_assets;
        let result = self.history.transaction_for_with_job_publication(
            &mut self.project,
            label,
            None,
            Some(publication),
            |history, project| {
                history.execute(
                    project,
                    Box::new(AddLayer {
                        layer: group,
                        index: None,
                    }),
                )?;
                for (id, index) in moves {
                    history
                        .execute(project, Box::new(MoveLayer::new(id, Some(group_id), index)))?;
                }
                Ok::<_, SessionError>(())
            },
            || {
                let displaced_data = database.take().map(|(db, linked)| {
                    let old_database = slot.replace(db);
                    let old_link = link.as_mut().and_then(|l| l.replace(linked));
                    *revision = revision.wrapping_add(1);
                    (old_database, old_link)
                });
                // Unlock only the metadata guard, as `commit_vector_import_as`.
                drop(link);
                let displaced_assets = assets
                    .take()
                    .map(|assets| std::mem::replace(current_assets, assets));
                (displaced_data, displaced_assets)
            },
        );
        if result.is_err()
            && self.project.layer(group_id).is_some()
            && let Some(assets) = assets.take()
        {
            // As the terrain commit: keep a partial publication's data.
            self.terrain_assets = assets;
        }
        let displaced = match result {
            Ok((_, displaced)) => displaced,
            Err(error) => {
                if let Some(path) = staging_path.filter(|p| p.exists()) {
                    return Err(SessionError::PrivatePreparation {
                        message: error.to_string(),
                        recovery_directory: path,
                    });
                }
                return Err(error);
            }
        };
        // Retired connections and stores are destroyed after History has
        // released its publication permit; the staged downloads last.
        drop(displaced);
        drop(keep_alive);
        drop(stagings);
        if had_assets {
            self.invalidate_terrain_edits();
        } else {
            self.terrain_model_changed();
        }
        self.scene.invalidate();
        tracing::info!(group=%group_id, recipe=%plan.recipe_id, "added basemap recipe");
        Ok((group_id.to_string(), added))
    }

    /// Begin, prepare and commit on the caller's thread: the CLI and the
    /// `catalog.recipe.run` row (inline, as `run_acquisition`).
    pub fn run_recipe(
        &mut self,
        plan: RecipePlan,
        request: JobRequest,
        options: AcquisitionOptions,
    ) -> Result<Started<RecipeOutcome>, SessionError> {
        let snapshot = match self.begin_recipe_job(plan, request, options, true)? {
            Started::New(snapshot) => snapshot,
            Started::Existing(record) => return Ok(Started::Existing(record)),
        };
        let prepared = snapshot.prepare()?;
        self.commit_recipe(prepared).map(Started::New)
    }
}

impl RecipeSnapshot {
    pub fn job_id(&self) -> &JobId {
        self.job.id()
    }

    /// Run the roles in order off the lock; see the module documentation.
    /// A cancel ends the job, publishing nothing. A failure ends it too
    /// unless the plan keeps completed roles; then the next roles still
    /// run and the failure is listed.
    pub fn prepare(self) -> Result<PreparedRecipe, SessionError> {
        let RecipeSnapshot {
            job,
            plan,
            cancel,
            publication,
            roles,
            options,
            basis,
        } = self;
        let flag = cancel.clone();
        if let Err(error) = job.start_unless_cancelled(&move || flag.load(Ordering::Acquire)) {
            return job.finish(Err(error), Vec::new(), None);
        }
        let mut completed: Vec<(String, RolePrepared)> = Vec::new();
        let mut failed: Vec<RecipeRoleOutcome> = Vec::new();
        let mut roles = roles.into_iter();
        while let Some((role, mut capture)) = roles.next() {
            let chained = match &mut capture.working {
                Working::Vector(vector) => {
                    match completed.iter().rev().find_map(|(_, r)| match &r.working {
                        PreparedWorking::Vector(v) => Some(v),
                        PreparedWorking::Terrain(_)
                        | PreparedWorking::Raster(_)
                        | PreparedWorking::RasterLink(_) => None,
                    }) {
                        Some(previous) => vector.chain_onto(previous),
                        None => Ok(()),
                    }
                }
                Working::Terrain(_) | Working::Raster(_) => Ok(()),
            };
            let result = chained
                .and_then(|()| prepare_role(&job, Some(&role), capture, &options))
                .and_then(|prepared| {
                    // Terrain can legitimately return an incomplete set of cells.
                    // A grouped Add needs explicit consent to keep that subset.
                    if !plan.keep_completed && prepared.snapshot.completeness != carto_catalog::Completeness::Complete {
                        return Err(AcquisitionFailure::Verify {
                            reason: "Incomplete coverage. Review the group and choose Keep completed layers to accept a subset.".into(),
                        }.into());
                    }
                    // The role's layer is staged for the group: its
                    // `add_layer`, reported in order (published at add_group).
                    if let Some(hook) = &options.stage_hook {
                        hook(Stage::AddLayer);
                    }
                    let stage = format!("{role}/{}", Stage::AddLayer.as_str());
                    if job.progress(&stage, 0, None) {
                        Ok(prepared)
                    } else {
                        Err(SessionError::Cancelled)
                    }
                });
            let cancelled = cancel.load(Ordering::Acquire) || job.cancel_requested();
            match result {
                Ok(prepared) if !cancelled => completed.push((role, prepared)),
                Ok(_) => return job.finish(Err(SessionError::Cancelled), Vec::new(), None),
                Err(error) if cancelled || is_cancel(&error) => {
                    drop(completed);
                    return job.finish(Err(SessionError::Cancelled), Vec::new(), None);
                }
                Err(error) => {
                    failed.push(failed_role(&role, &error));
                    if !plan.keep_completed {
                        drop(completed);
                        let mut outcomes = failed;
                        outcomes
                            .extend(roles.map(|(r, _)| role_outcome(&r, RoleStatus::NotRun, None)));
                        let value = serde_json::json!({
                            "recipe_id":plan.recipe_id,
                            "recipe_plan_id":plan.recipe_plan_id,
                            "group_id": null,
                            "group_name": plan.group_name,
                            "partial": false,
                            "roles": outcomes,
                        });
                        let error = SessionError::Other(format!("{role}: {error}"));
                        return job.finish(Err(error), Vec::new(), Some(value));
                    }
                }
            }
        }
        if completed.is_empty() && !plan.roles.iter().any(|r| r.local.is_some()) {
            let reasons: Vec<String> = failed
                .iter()
                .map(|f| format!("{}: {}", f.role, f.reason.as_deref().unwrap_or("failed")))
                .collect();
            let value = serde_json::json!({
                "recipe_id":plan.recipe_id,
                "recipe_plan_id":plan.recipe_plan_id,
                "group_id": null,
                "group_name": plan.group_name,
                "partial": false,
                "roles": failed,
            });
            let error = SessionError::Other(format!(
                "no role of {} could be added: {}",
                plan.title,
                reasons.join("; ")
            ));
            return job.finish(Err(error), Vec::new(), Some(value));
        }
        Ok(PreparedRecipe {
            job,
            plan,
            cancel,
            publication,
            completed,
            failed,
            basis,
        })
    }
}

/// Why a role cannot be acquired for its area; `None` when it can.
fn missing_reason(
    dataset_id: &str,
    plan: Option<&carto_catalog::AcquisitionPlan>,
) -> Option<String> {
    let Some(plan) = plan else {
        return Some(format!("{dataset_id} is not in this build's catalog"));
    };
    if !plan.blockers.is_empty() {
        let reasons: Vec<String> = plan.blockers.iter().map(Blocker::reason).collect();
        return Some(reasons.join("; "));
    }
    if !RUNNABLE_PROVIDERS.contains(&plan.provider_id.as_str()) {
        let owner = pending_owner(&plan.provider_id, &plan.stages);
        return Some(format!("provider unavailable in this build ({owner})"));
    }
    None
}

/// The blockers a missing role refuses a run with.
fn missing_blockers(role: &RecipePlanRole) -> Vec<Blocker> {
    match &role.plan {
        Some(plan) if !plan.blockers.is_empty() => plan.blockers.clone(),
        _ => vec![Blocker::ProviderUnavailable {
            owner: format!(
                "{}: {}",
                role.role,
                role.missing.as_deref().unwrap_or("not in this build")
            ),
        }],
    }
}

/// The recipe plan of `roles` over `area`.
fn assemble_plan(
    recipe: &carto_catalog::BasemapRecipe,
    area: carto_catalog::Area,
    fits: bool,
    keep_completed: bool,
    roles: Vec<RecipePlanRole>,
    cached_on: &str,
) -> RecipePlan {
    let missing_roles: Vec<MissingRole> = roles
        .iter()
        .filter_map(|r| {
            r.missing.as_ref().map(|reason| MissingRole {
                role: r.role.clone(),
                reason: reason.clone(),
            })
        })
        .collect();
    let runnable: Vec<(&str, &carto_catalog::AcquisitionPlan)> = roles
        .iter()
        .filter(|r| r.missing.is_none())
        .filter_map(|r| r.plan.as_ref().map(|p| (r.role.as_str(), p)))
        .collect();
    let mut stages: Vec<String> = runnable
        .iter()
        .flat_map(|(role, plan)| {
            plan.stages
                .iter()
                .map(move |s| format!("{role}/{}", s.as_str()))
        })
        .collect();
    stages.push(RECIPE_ADD_GROUP_STAGE.into());
    let local = roles.iter().any(|r| r.local.is_some());
    let total_download_bytes = if runnable.is_empty() && local {
        Estimate::known(0)
    } else if runnable.is_empty() {
        Estimate::unknown("no role can be acquired for this area")
    } else {
        let unknown = runnable.iter().find_map(|(role, plan)| {
            let e = &plan.estimates.download_bytes;
            e.value
                .is_none()
                .then(|| format!("{role}: {}", e.reason.as_deref().unwrap_or("not estimated")))
        });
        match unknown {
            Some(reason) => Estimate::unknown(reason),
            None => Estimate::known(
                runnable
                    .iter()
                    .filter_map(|(_, p)| p.estimates.download_bytes.value)
                    .sum(),
            ),
        }
    };
    let required_gap = roles.iter().any(|r| r.required && r.missing.is_some());
    let acquirable = fits
        && !required_gap
        && (missing_roles.is_empty() || keep_completed)
        && (local || !runnable.is_empty());
    let mut plan = RecipePlan {
        recipe_plan_id: String::new(),
        scale_denominator: recipe.scale_denominator,
        recipe_id: recipe.id.clone(),
        recipe_version: recipe.version,
        title: recipe.title.clone(),
        group_name: recipe.group_name.clone(),
        area,
        fits,
        keep_completed,
        roles,
        missing_roles,
        stages,
        total_download_bytes,
        acquirable,
        cached_on: cached_on.into(),
    };
    plan.recipe_plan_id = plan.expected_id();
    plan
}
