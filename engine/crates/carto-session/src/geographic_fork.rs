//! Capture the original document and destination before doing geographic data work.
//! Only the normal Command changes the visible map, after review of the private generation.
pub(crate) mod invocation;
use crate::{
    Session, SessionError,
    derived_result::{ResultLease, StagedEdit, StagedResult},
};
use carto_core::{
    Layer, LayerId, LayerKind, Project, VectorSource,
    command::{Command, CommandError},
    geographic_fork::GeographicFork,
};
use carto_data::derived_result::geographic::{
    ResolveGeography, prepare_source_comparison, settle_source_comparison,
};
use carto_data::{
    Database,
    derived_result::geographic::{FeatureEdit, ForkStage, prepare_edit, prepare_fork},
};
use carto_terrain::TerrainReadControl;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use uuid::Uuid;

fn err(message: impl ToString) -> SessionError {
    SessionError::Other(message.to_string())
}
fn digest(value: &impl Serialize) -> Result<String, SessionError> {
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(value).map_err(err)?)
    ))
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum GeographicAction {
    Fork {
        source: LayerId,
        source_key: String,
        name: String,
    },
    CurateLookout {
        layer: LayerId,
        update: Box<carto_data::derived_result::geographic::LookoutUpdate>,
    },
    CompareSource {
        layer: LayerId,
    },
    ResolveSource {
        layer: LayerId,
        choices: BTreeMap<String, ResolveGeography>,
    },
    DiscardComparison {
        layer: LayerId,
    },
    Edit {
        layer: LayerId,
        edit: FeatureEdit,
    },
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GeographicRequest {
    pub operation_id: Uuid,
    pub expected_revision: u64,
    pub action: GeographicAction,
}
impl GeographicRequest {
    pub fn target(&self) -> LayerId {
        match self.action {
            GeographicAction::Fork { source, .. } => source,
            GeographicAction::CurateLookout { layer, .. }
            | GeographicAction::Edit { layer, .. }
            | GeographicAction::CompareSource { layer }
            | GeographicAction::ResolveSource { layer, .. }
            | GeographicAction::DiscardComparison { layer } => layer,
        }
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ForkReview {
    pub operation_id: Uuid,
    pub fork: GeographicFork,
    pub affected: Vec<String>,
    pub revision: u64,
    pub digest: String,
}
pub enum BeginGeographicEdit {
    Applied(LayerId),
    New(Box<GeographicWork>),
}
pub struct GeographicWork {
    owner: crate::derived_result::ReadOwner,
    lease: ResultLease,
    document: carto_core::DocumentId,
    db: Database,
    source: Layer,
    prior: Option<GeographicFork>,
    incoming_source: Option<String>,
    request: GeographicRequest,
    signature: String,
}
pub struct ReviewedGeographicEdit {
    stage: ForkStage,
    lease: ResultLease,
    before: Option<(GeographicFork, Layer)>,
    output: Layer,
    pub review: ForkReview,
}
pub struct GeographicInspection {
    owner: crate::derived_result::ReadOwner,
    database: carto_data::DatabaseReadCapture,
    fork: GeographicFork,
    revision: u64,
}
impl GeographicInspection {
    pub fn read(
        self,
        query: carto_data::derived_result::geographic::GeographicQuery,
        control: &TerrainReadControl,
    ) -> Result<(u64, carto_data::derived_result::geographic::GeographicPage), SessionError> {
        self.owner.read(control, || {
            let snapshot = self
                .database
                .prepare_cancellable(control, "geographic-inspection")?;
            Ok((
                self.revision,
                carto_data::derived_result::geographic::inspect_geographic(
                    snapshot.database(),
                    &self.fork,
                    query,
                    control,
                )?,
            ))
        })
    }
}
impl Session {
    pub fn snapshot_geographic_inspection(
        &self,
        layer: LayerId,
    ) -> Result<GeographicInspection, SessionError> {
        let fork = self
            .project
            .geographic_forks
            .get(&layer)
            .ok_or_else(|| err("Select an editable geographic layer."))?
            .clone();
        Ok(GeographicInspection {
            owner: crate::derived_result::ReadOwner::capture(self)?,
            database: self
                .database()
                .ok_or(SessionError::NoDatabase)?
                .capture_read_snapshot()?,
            fork,
            revision: self.revision(),
        })
    }
    pub fn geographic_forks(&self) -> Vec<&GeographicFork> {
        self.project.geographic_forks.values().collect()
    }
    pub fn begin_geographic_edit(
        &self,
        request: GeographicRequest,
    ) -> Result<BeginGeographicEdit, SessionError> {
        self.begin_geographic_edit_controlled(request, TerrainReadControl::new(128 << 20)?)
    }
    pub fn begin_geographic_edit_controlled(
        &self,
        request: GeographicRequest,
        control: TerrainReadControl,
    ) -> Result<BeginGeographicEdit, SessionError> {
        self.terrain_writable()?;
        let id = request.operation_id;
        if id.is_nil() {
            return Err(err("Choose a fresh operation identity."));
        }
        let signature = digest(&request)?;
        for fork in self.project.geographic_forks.values() {
            if let Some(saved) = fork.applied.get(&id) {
                if *saved != signature {
                    return Err(err(
                        "This operation was already used with different inputs.",
                    ));
                }
                return Ok(BeginGeographicEdit::Applied(fork.layer_id));
            }
        }
        if request.expected_revision != self.revision() {
            return Err(err(
                "The document changed. Review the current geographic layer.",
            ));
        }
        let target = request.target();
        let layer = self
            .project
            .layer(target)
            .ok_or_else(|| err("The selected geographic layer is unavailable."))?
            .clone();
        if !matches!(
            layer.kind,
            LayerKind::Vector {
                source: VectorSource::Table { .. },
                ..
            }
        ) {
            return Err(err(
                "Select a locally acquired vector table or an editable geographic layer.",
            ));
        }
        let (prior, targets) = match &request.action {
            GeographicAction::Fork { name, .. } => {
                if name.trim().is_empty()
                    || name.len() > 256
                    || name.chars().any(char::is_control)
                    || self.project.layer(LayerId(id)).is_some()
                {
                    return Err(err(
                        "Give this new editable copy a name and a fresh identity.",
                    ));
                }
                if self.project.geographic_forks.contains_key(&target) {
                    return Err(err(
                        "Select an original source. An editable geographic copy is already a local edit target.",
                    ));
                }
                (None, vec![])
            }
            GeographicAction::CurateLookout { .. }
            | GeographicAction::Edit { .. }
            | GeographicAction::CompareSource { .. }
            | GeographicAction::ResolveSource { .. }
            | GeographicAction::DiscardComparison { .. } => (
                Some(
                    self.project
                        .geographic_forks
                        .get(&target)
                        .ok_or_else(|| {
                            err("Create an editable local copy before changing source geography.")
                        })?
                        .clone(),
                ),
                vec![target],
            ),
        };
        let incoming_source = if matches!(request.action, GeographicAction::CompareSource { .. }) {
            let prior = prior
                .as_ref()
                .ok_or_else(|| err("Select a saved geographic fork."))?;
            let (table, geom, crs) = self.layer_table(&prior.source_id.to_string())?;
            if &prior.crs != crs || prior.geometry_column != geom {
                return Err(err(
                    "Incoming coordinates differ in CRS or geometry column. Reconcile the source before comparing.",
                ));
            }
            Some(table.to_owned())
        } else {
            None
        };
        Ok(BeginGeographicEdit::New(Box::new(GeographicWork {
            lease: self.capture_result_lease(targets, control)?,
            owner: crate::derived_result::ReadOwner::capture(self)?,
            document: self.document_id(),
            db: self
                .database()
                .ok_or(SessionError::NoDatabase)?
                .try_clone()?,
            source: layer,
            incoming_source,
            prior,
            request,
            signature,
        })))
    }
    pub fn commit_geographic_edit(
        &mut self,
        prepared: ReviewedGeographicEdit,
        accepted: &str,
    ) -> Result<LayerId, SessionError> {
        let ReviewedGeographicEdit {
            stage,
            lease,
            before,
            output,
            review,
        } = prepared;
        lease.check(self)?;
        if accepted != review.digest {
            return Err(err(
                "The geographic edit differs from the reviewed preview.",
            ));
        }
        let id = output.id;
        let run = review.operation_id;
        let cmd = ReplaceFork {
            before,
            after: (review.fork, output),
        };
        self.publish_staged_command(
            &lease,
            StagedEdit {
                operation_id: run,
                command: Box::new(cmd),
                stage: Box::new(stage),
                assets: None,
            },
            || Ok(()),
            |p| {
                p.geographic_forks
                    .get(&id)
                    .is_some_and(|f| f.applied.contains_key(&run))
            },
        )?;
        Ok(id)
    }
}
impl GeographicWork {
    pub fn prepare(self) -> Result<ReviewedGeographicEdit, SessionError> {
        let control = self.lease.control().clone();
        let owner = self.owner.clone();
        owner.read(&control, || self.prepare_inner())
    }
    fn prepare_inner(self) -> Result<ReviewedGeographicEdit, SessionError> {
        let Self {
            owner: _,
            lease,
            document,
            incoming_source,
            db,
            source,
            prior,
            request,
            signature,
        } = self;
        let id = request.operation_id;
        let (stage, mut output, before) = match (&request.action, prior) {
            (
                GeographicAction::Fork {
                    source_key, name, ..
                },
                None,
            ) => {
                let LayerKind::Vector {
                    source:
                        VectorSource::Table {
                            table,
                            geometry_column,
                            crs,
                            ..
                        },
                    style,
                    ..
                } = &source.kind
                else {
                    return Err(err("Original physical vector source unavailable."));
                };
                let stage = prepare_fork(
                    db,
                    source.id,
                    table,
                    source_key,
                    geometry_column,
                    crs.clone(),
                    LayerId(id),
                    id,
                    signature,
                    lease.control(),
                )?;
                let layer = Layer::vector(
                    name,
                    VectorSource::Table {
                        table: stage.fork.current_table(),
                        geometry_column: geometry_column.clone(),
                        crs: crs.clone(),
                        derived: None,
                    },
                    style.clone(),
                );
                (stage, layer, None)
            }
            (action, Some(fork)) => {
                let stage = match action {
                    GeographicAction::Edit { edit, .. } => {
                        prepare_edit(db, &fork, id, signature, edit, lease.control())?
                    }
                    GeographicAction::CurateLookout { update, .. } => {
                        carto_data::derived_result::geographic::prepare_lookout_update(
                            db,
                            &fork,
                            id,
                            signature,
                            update,
                            lease.control(),
                        )?
                    }
                    GeographicAction::CompareSource { .. } => prepare_source_comparison(
                        db,
                        &fork,
                        incoming_source
                            .as_deref()
                            .ok_or_else(|| err("Missing incoming source."))?,
                        id,
                        signature,
                        lease.control(),
                    )?,
                    GeographicAction::ResolveSource { choices, .. } => settle_source_comparison(
                        db,
                        &fork,
                        id,
                        signature,
                        Some(choices),
                        lease.control(),
                    )?,
                    GeographicAction::DiscardComparison { .. } => {
                        settle_source_comparison(db, &fork, id, signature, None, lease.control())?
                    }
                    GeographicAction::Fork { .. } => {
                        return Err(err(
                            "Select an original source to create a new editable copy.",
                        ));
                    }
                };
                let mut layer = source.clone();
                let LayerKind::Vector {
                    source: VectorSource::Table { table, .. },
                    ..
                } = &mut layer.kind
                else {
                    return Err(err("Editable copy is unavailable."));
                };
                *table = stage.fork.current_table();
                (stage, layer, Some((fork, source)))
            }
            _ => return Err(err("The geographic edit does not target its saved fork.")),
        };
        output.id = stage.fork.layer_id;
        let review = ForkReview {
            operation_id: id,
            digest: digest(&(document, &request, &stage.fork, &stage.changed_features))?,
            revision: lease.revision(),
            fork: stage.fork.clone(),
            affected: stage.changed_features.clone(),
        };
        Ok(ReviewedGeographicEdit {
            stage,
            lease,
            before,
            output,
            review,
        })
    }
}
impl StagedResult for ForkStage {
    fn commit_stage(&mut self) -> Result<(), SessionError> {
        Ok(self.commit()?)
    }
    fn retain_stage(&mut self) {
        self.retain()
    }
}
#[derive(Debug)]
struct ReplaceFork {
    before: Option<(GeographicFork, Layer)>,
    after: (GeographicFork, Layer),
}
impl ReplaceFork {
    fn swap(
        p: &mut Project,
        id: LayerId,
        old: Option<&(GeographicFork, Layer)>,
        new: Option<&(GeographicFork, Layer)>,
    ) -> Result<(), CommandError> {
        if p.geographic_forks.get(&id) != old.map(|pair| &pair.0)
            || p.layer(id) != old.map(|pair| &pair.1)
        {
            return Err(CommandError::Other(
                "The editable layer changed before this history step.".into(),
            ));
        }
        // Retain the checked generation for inspection. Only a still-current cohort
        // can supply numerical analysis, including when Undo restores the earlier evidence.
        let pins = p
            .visibility
            .iter()
            .flat_map(|v| v.scenarios.iter())
            .filter_map(|scenario| {
                let cohort = scenario.cohort.as_ref()?;
                if cohort.definition.source_fork != id {
                    return None;
                }
                Some((scenario.id.clone(), cohort))
            })
            .map(|(scenario, cohort)| {
                let current = new
                    .map(|(fork, _)| {
                        carto_data::derived_result::geographic::cohort::source_stamp(
                            fork,
                            &cohort.definition,
                        )
                    })
                    .transpose()
                    .map_err(|e| CommandError::Other(e.to_string()))?;
                let membership = (current.as_ref() == Some(&cohort.source_sha256)
                    && p.layer(cohort.snapshot.layer_id).is_some())
                .then(|| cohort.snapshot.clone());
                Ok((scenario, membership))
            })
            .collect::<Result<BTreeMap<_, _>, CommandError>>()?;
        if let Some(v) = &mut p.visibility {
            for s in &mut v.scenarios {
                if let Some(snapshot) = pins.get(&s.id) {
                    s.membership.clone_from(snapshot);
                }
            }
        }
        match new {
            Some((fork, layer)) => {
                if let Some(existing) = p.layer_mut(id) {
                    *existing = layer.clone();
                } else {
                    p.layers.push(layer.clone());
                }
                p.geographic_forks.insert(id, fork.clone());
            }
            None => {
                p.detach(id);
                p.geographic_forks.remove(&id);
            }
        }
        if old.is_some_and(|(f, _)| !f.lookout_records.is_empty())
            != new.is_some_and(|(f, _)| !f.lookout_records.is_empty())
        {
            p.refresh_schema_version();
        }
        Ok(())
    }
}
impl Command for ReplaceFork {
    fn label(&self) -> String {
        if self.before.is_some() {
            "Edit geographic features".into()
        } else {
            format!("Create editable copy {}", self.after.1.name)
        }
    }
    fn touches_data(&self) -> bool {
        true
    }
    fn changes(&self) -> carto_core::command::ChangeSet {
        use carto_core::command::{ChangeFacet, ChangeSet};
        let mut changes = ChangeSet::default();
        changes.add_layer(self.after.0.layer_id, ChangeFacet::Data);
        if self.before.is_none() {
            changes.add_layer(self.after.0.layer_id, ChangeFacet::Tree);
        }
        changes
    }
    fn apply(&mut self, p: &mut Project) -> Result<(), CommandError> {
        Self::swap(p, self.after.1.id, self.before.as_ref(), Some(&self.after))
    }
    fn revert(&mut self, p: &mut Project) -> Result<(), CommandError> {
        Self::swap(p, self.after.1.id, Some(&self.after), self.before.as_ref())
    }
}

#[cfg(test)]
mod tests;
