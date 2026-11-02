//! Cohort membership is a saved, reviewed data product in the source CRS. Map layer
//! visibility, frame focus and representation overrides do not participate in this calculation.
use crate::{
    Session, SessionError,
    derived_result::{ReadOwner, ResultLease, StagedEdit, StagedResult},
};
use carto_core::{
    DocumentId, Layer, LayerId, LayerKind, Project, VectorSource,
    command::{Command, CommandError},
    geographic_fork::GeographicFork,
    visibility::{
        ScenarioClaim, SetVisibilitySettings, VisibilityScenario, VisibilitySettings, cohorts::*,
    },
};
use carto_data::{
    Database,
    derived_result::geographic::cohort::{self, CohortPreviewRow, CohortTable},
};
use carto_terrain::TerrainReadControl;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

fn error(m: impl ToString) -> SessionError {
    SessionError::Other(m.to_string())
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ScenarioRequest {
    pub operation_id: Uuid,
    pub expected_revision: u64,
    pub scenario_id: String,
    pub definition: CohortDefinition,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ScenarioReview {
    pub revision: u64,
    pub scenario_id: String,
    pub receipt: CohortReceipt,
    pub rows: Vec<CohortPreviewRow>,
    pub removed_ids: Vec<String>,
    pub digest: String,
}
pub struct ScenarioWork {
    db: Database,
    fork: GeographicFork,
    previous: VisibilitySettings,
    previous_layer: Option<Layer>,
    request: ScenarioRequest,
    document: DocumentId,
    lease: ResultLease,
    owner: ReadOwner,
}
pub struct ReviewedScenario {
    pub review: ScenarioReview,
    lease: ResultLease,
    stage: CohortTable,
    before: VisibilitySettings,
    after: VisibilitySettings,
    previous_layer: Option<Layer>,
    output: Layer,
}
impl Session {
    pub fn preview_lookout_season_link(
        &self,
        draft: carto_catalog::lookout_seasons::SeasonLinkDraft,
    ) -> Result<carto_core::lookout_evidence::LookoutRecord, SessionError> {
        self.documented_lookout_seasons()?
            .propose(draft)
            .map_err(error)
    }
    pub fn documented_lookout_seasons(
        &self,
    ) -> Result<&'static carto_catalog::lookout_seasons::SeasonManifest, SessionError> {
        carto_catalog::lookout_seasons::documented_seasons().map_err(error)
    }

    pub fn begin_observer_scenario(
        &self,
        request: ScenarioRequest,
        control: TerrainReadControl,
    ) -> Result<ScenarioWork, SessionError> {
        self.check_revision(Some(request.expected_revision))?;
        self.terrain_writable()?;
        request.definition.validate().map_err(error)?;
        if request.operation_id.is_nil()
            || request.scenario_id.trim().is_empty()
            || request.scenario_id.len() > 256
            || request.scenario_id.chars().any(char::is_control)
        {
            return Err(error("Choose a stable scenario ID and an operation ID."));
        }
        let settings = self.project.visibility.clone().ok_or_else(|| {
            error("Save the visibility assumptions before defining observer scenarios.")
        })?;
        let id = request.definition.source_fork;
        let fork = self
            .project
            .geographic_forks
            .get(&id)
            .ok_or_else(|| error("Choose a locally editable lookout point layer."))?
            .clone();
        self.project
            .layer(id)
            .ok_or_else(|| error("Restore the editable lookout point layer."))?;
        let saved = settings
            .scenarios
            .iter()
            .find(|s| s.id == request.scenario_id);
        if saved.is_some_and(|s| s.membership.is_some() && s.cohort.is_none()) {
            return Err(error(
                "This scenario is bound to a membership snapshot without an editable cohort recipe. Choose a new scenario ID.",
            ));
        }
        let old_layer = saved
            .and_then(|s| s.cohort.as_ref())
            .map(|r| r.snapshot.layer_id);
        let previous_layer = old_layer
            .map(|id| {
                self.project.layer(id).cloned().ok_or_else(|| {
                    error("Restore the saved cohort layer before refreshing its membership.")
                })
            })
            .transpose()?;
        if self.project.layer(LayerId(request.operation_id)).is_some()
            || settings
                .scenarios
                .iter()
                .filter_map(|s| s.cohort.as_ref())
                .any(|r| r.generation == request.operation_id)
        {
            return Err(error(
                "This operation ID already belongs to an applied scenario. Inspect its saved receipt.",
            ));
        }
        let targets = std::iter::once(id).chain(old_layer).collect();
        Ok(ScenarioWork {
            db: self
                .database()
                .ok_or(SessionError::NoDatabase)?
                .try_clone()?,
            fork,
            previous: settings,
            previous_layer,
            request,
            document: self.document_id(),
            lease: self.capture_result_lease(targets, control)?,
            owner: ReadOwner::capture(self)?,
        })
    }
    pub fn commit_observer_scenario(
        &mut self,
        work: ReviewedScenario,
        accepted: &str,
    ) -> Result<LayerId, SessionError> {
        if work.review.digest != accepted {
            return Err(error(
                "The decision ledger differs from the accepted preview.",
            ));
        }
        let generation = work.review.receipt.generation;
        let id = work.output.id;
        let scenario = work.review.scenario_id;
        let command = ReplaceCohort {
            settings: SetVisibilitySettings::new(Some(work.before), work.after),
            previous_layer: work.previous_layer,
            output: work.output,
        };
        self.publish_staged_command(
            &work.lease,
            StagedEdit {
                operation_id: generation,
                command: Box::new(command),
                stage: Box::new(work.stage),
                assets: None,
            },
            || Ok(()),
            |p| {
                p.visibility.as_ref().is_some_and(|v| {
                    v.scenarios.iter().any(|s| {
                        s.id == scenario
                            && s.cohort
                                .as_ref()
                                .is_some_and(|r| r.generation == generation)
                    })
                })
            },
        )?;
        Ok(id)
    }
}
impl ScenarioWork {
    pub fn prepare(self) -> Result<ReviewedScenario, SessionError> {
        let ctl = self.lease.control().clone();
        self.owner.clone().read(&ctl, || self.prepare_inner())
    }
    fn prepare_inner(self) -> Result<ReviewedScenario, SessionError> {
        let req = &self.request;
        let old = self
            .previous
            .scenarios
            .iter()
            .find(|s| s.id == req.scenario_id);
        let prior = old.and_then(|s| s.cohort.as_ref());
        if prior.is_some_and(|p| p.definition.source_fork != self.fork.layer_id) {
            return Err(error(
                "A scenario cannot silently replace its physical site inventory. Choose a new scenario for another source.",
            ));
        }
        let id = self
            .previous_layer
            .as_ref()
            .map_or(LayerId(req.operation_id), |l| l.id);
        let prepared = cohort::prepare_cohort(
            self.db,
            &self.fork,
            &req.definition,
            cohort::CohortDestination {
                generation: req.operation_id,
                output: id,
                source_revision: self.lease.revision(),
            },
            prior,
            self.lease.control(),
        )?;
        let source = VectorSource::Table {
            table: prepared.receipt.table(),
            geometry_column: "geom".into(),
            crs: self.fork.crs.clone(),
            derived: None,
        };
        let output = if let Some(layer) = &self.previous_layer {
            let mut layer = layer.clone();
            let LayerKind::Vector { source: s, .. } = &mut layer.kind else {
                return Err(error(
                    "The former scenario layer is no longer a physical point table.",
                ));
            };
            if !matches!(&*s,VectorSource::Table{table,..} if prior.is_some_and(|r|*table==r.table()))
            {
                return Err(error(
                    "The saved scenario layer no longer refers to its membership ledger.",
                ));
            }
            *s = source;
            layer
        } else {
            let style =
                crate::library::default_style_for("Observer membership", &["POINT"], "geom", &[]);
            let mut layer = Layer::vector(
                format!("{} observer membership", req.scenario_id),
                source,
                style,
            );
            layer.visible = false;
            layer.id = id;
            layer
        };
        let claim = match req.definition.question {
            CohortQuestion::AllDocumentedSites => ScenarioClaim::DocumentedSites,
            CohortQuestion::StandingInObservation => ScenarioClaim::StandingStructures,
            _ => match old.map(|s| s.claim) {
                Some(ScenarioClaim::CurrentOperating) => ScenarioClaim::CurrentOperating,
                Some(ScenarioClaim::HistoricalOperating) => ScenarioClaim::HistoricalOperating,
                _ => {
                    if matches!(
                        req.definition.question,
                        CohortQuestion::OperatingDuring { .. }
                    ) {
                        ScenarioClaim::HistoricalOperating
                    } else {
                        ScenarioClaim::CurrentOperating
                    }
                }
            },
        };
        let new = VisibilityScenario {
            id: req.scenario_id.clone(),
            claim,
            membership: Some(prepared.receipt.snapshot.clone()),
            cohort: Some(prepared.receipt.clone()),
        };
        let mut after = self.previous.clone();
        if let Some(saved) = after.scenarios.iter_mut().find(|s| s.id == req.scenario_id) {
            *saved = new
        } else {
            after.scenarios.push(new)
        }
        after.revision = after
            .revision
            .checked_add(1)
            .ok_or_else(|| error("Visibility revision limit reached."))?;
        after.validate().map_err(error)?;
        let digest = format!(
            "{:x}",
            Sha256::digest(
                serde_json::to_vec(&(self.document, req, &prepared.receipt)).map_err(error)?
            )
        );
        Ok(ReviewedScenario {
            review: ScenarioReview {
                revision: self.lease.revision(),
                scenario_id: req.scenario_id.clone(),
                receipt: prepared.receipt,
                rows: prepared.rows,
                removed_ids: prepared.removed_ids,
                digest,
            },
            lease: self.lease,
            stage: prepared.stage,
            before: self.previous,
            after,
            previous_layer: self.previous_layer,
            output,
        })
    }
}
impl StagedResult for CohortTable {
    fn commit_stage(&mut self) -> Result<(), SessionError> {
        Ok(self.commit()?)
    }
    fn retain_stage(&mut self) {
        self.retain()
    }
}
#[derive(Debug)]
struct ReplaceCohort {
    settings: SetVisibilitySettings,
    previous_layer: Option<Layer>,
    output: Layer,
}
impl Command for ReplaceCohort {
    fn label(&self) -> String {
        "Save observer scenario".into()
    }
    fn touches_data(&self) -> bool {
        true
    }
    fn apply(&mut self, p: &mut Project) -> Result<(), CommandError> {
        if p.layer(self.output.id) != self.previous_layer.as_ref() {
            return Err(CommandError::Other(
                "The cohort destination changed.".into(),
            ));
        }
        self.settings.apply(p)?;
        if let Some(l) = p.layer_mut(self.output.id) {
            *l = self.output.clone()
        } else {
            p.layers.push(self.output.clone())
        }
        Ok(())
    }
    fn revert(&mut self, p: &mut Project) -> Result<(), CommandError> {
        if p.layer(self.output.id) != Some(&self.output) {
            return Err(CommandError::Other(
                "The cohort destination changed.".into(),
            ));
        }
        self.settings.revert(p)?;
        if let Some(l) = &self.previous_layer {
            if let Some(existing) = p.layer_mut(l.id) {
                *existing = l.clone()
            }
        } else {
            p.detach(self.output.id);
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ScenarioInspection {
    pub revision: u64,
    pub scenario_id: String,
    pub current: bool,
    pub receipt: CohortReceipt,
    pub page: cohort::CohortPage,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ScenarioSourceAudit {
    pub revision: u64,
    pub scenario_id: String,
    pub current: bool,
    pub receipt: CohortReceipt,
    /// The currently declared total eye height fallback, distinct from measured heights in a saved cohort.
    pub declared_fallback_m: Option<f64>,
    pub page: cohort::audit::SourceAuditPage,
}

pub struct ScenarioRead {
    fallback_m: Option<f64>,
    db: Database,
    revision: u64,
    id: String,
    current: bool,
    receipt: CohortReceipt,
    owner: ReadOwner,
}
impl Session {
    pub fn capture_observer_scenario(&self, id: String) -> Result<ScenarioRead, SessionError> {
        let scenario = self
            .project
            .visibility
            .as_ref()
            .and_then(|v| v.scenarios.iter().find(|s| s.id == id))
            .ok_or_else(|| error("Choose a saved observer scenario."))?;
        let receipt = scenario
            .cohort
            .clone()
            .ok_or_else(|| error("This scenario has no saved evidence ledger."))?;
        let source = receipt.definition.source_fork;
        let current = scenario.membership.as_ref() == Some(&receipt.snapshot)
            && self.project.layer(source).is_some()
            && self.project.layer(receipt.snapshot.layer_id).is_some()
            && self
                .project
                .geographic_forks
                .get(&source)
                .map(|fork| cohort::source_stamp(fork, &receipt.definition))
                .transpose()?
                .as_ref()
                == Some(&receipt.source_sha256);
        Ok(ScenarioRead {
            fallback_m: self
                .project
                .visibility
                .as_ref()
                .and_then(|v| v.observer_height_m),
            db: self
                .database()
                .ok_or(SessionError::NoDatabase)?
                .try_clone()?,
            revision: self.revision(),
            id,
            current,
            receipt,
            owner: ReadOwner::capture(self)?,
        })
    }
}
impl ScenarioRead {
    pub fn audit(
        self,
        after: Option<String>,
        filter: Option<Membership>,
        ctl: &TerrainReadControl,
    ) -> Result<ScenarioSourceAudit, SessionError> {
        self.owner.clone().read(ctl, || {
            let page =
                cohort::audit::read_audit(self.db, &self.receipt, after.as_deref(), filter, ctl)?;
            Ok(ScenarioSourceAudit {
                revision: self.revision,
                scenario_id: self.id,
                current: self.current,
                receipt: self.receipt,
                declared_fallback_m: self.fallback_m,
                page,
            })
        })
    }
    pub fn read(
        self,
        after: Option<String>,
        ctl: &TerrainReadControl,
    ) -> Result<ScenarioInspection, SessionError> {
        let owner = self.owner.clone();
        owner.read(ctl, || {
            let page = cohort::read_saved(self.db, &self.receipt, after, ctl)?;
            Ok(ScenarioInspection {
                revision: self.revision,
                scenario_id: self.id,
                current: self.current,
                receipt: self.receipt,
                page,
            })
        })
    }
}

pub(crate) enum ScenarioCall {
    Read(ScenarioRead, Option<String>),
    Audit(ScenarioRead, Option<String>, Option<Membership>),
    Change(Box<ScenarioWork>, Option<String>),
}
pub(crate) enum ScenarioDone {
    Report(serde_json::Value),
    Apply(Box<ReviewedScenario>, String),
}
impl ScenarioCall {
    pub(crate) fn capture(
        s: &Session,
        a: &mut crate::capabilities::registry::Arguments,
        id: &str,
    ) -> Result<Self, SessionError> {
        if id == "terrain.visibility.scenario.audit" {
            return Ok(Self::Audit(
                s.capture_observer_scenario(a.str("scenario_id")?)?,
                a.opt("after")?,
                a.opt("membership")?,
            ));
        }
        if id == "terrain.visibility.scenario.get" {
            return Ok(Self::Read(
                s.capture_observer_scenario(a.str("scenario_id")?)?,
                a.opt("after")?,
            ));
        }
        let request: ScenarioRequest = a.get("request")?;
        let accepted = if id == "terrain.visibility.scenario.apply" {
            let mut targets = vec![request.definition.source_fork];
            if let Some(out) = s
                .project
                .visibility
                .as_ref()
                .and_then(|v| v.scenarios.iter().find(|r| r.id == request.scenario_id))
                .and_then(|r| r.cohort.as_ref())
            {
                targets.push(out.snapshot.layer_id);
            }
            s.check_terrain_write_constraints(
                &targets,
                crate::constraint_edits::EditIntent::Capability,
            )?;
            Some(a.str("preview_digest")?)
        } else {
            None
        };
        Ok(Self::Change(
            Box::new(s.begin_observer_scenario(request, TerrainReadControl::new(128 << 20)?)?),
            accepted,
        ))
    }
    pub(crate) fn prepare(self) -> Result<ScenarioDone, SessionError> {
        use crate::capabilities::registry::result_json;
        Ok(match self {
            Self::Audit(work, after, filter) => ScenarioDone::Report(result_json(&work.audit(
                after,
                filter,
                &TerrainReadControl::new(128 << 20)?,
            )?)?),
            Self::Read(work, after) => ScenarioDone::Report(result_json(
                &work.read(after, &TerrainReadControl::new(128 << 20)?)?,
            )?),
            Self::Change(work, accepted) => {
                let staged = work.prepare()?;
                match accepted {
                    Some(digest) => ScenarioDone::Apply(Box::new(staged), digest),
                    None => ScenarioDone::Report(result_json(&staged.review)?),
                }
            }
        })
    }
}
impl ScenarioDone {
    pub(crate) fn finish(
        self,
        s: &mut Session,
    ) -> Result<(serde_json::Value, &'static str), SessionError> {
        Ok(match self {
            Self::Report(report) => (report, "Inspected observer membership and evidence"),
            Self::Apply(work, digest) => (
                crate::capabilities::registry::result_json(&ScenarioApplied {
                    layer: s.commit_observer_scenario(*work, &digest)?,
                })?,
                "Saved the reviewed observer scenario",
            ),
        })
    }
}

#[derive(Serialize, JsonSchema)]
pub struct ScenarioApplied {
    pub layer: LayerId,
}
