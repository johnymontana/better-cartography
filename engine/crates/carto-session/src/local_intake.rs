//! Prepare a local source collection off the document lock, then admit its
//! selected map layers and attribute tables in one ordinary History change.
pub(crate) mod invocation;
mod refresh;
pub use refresh::*;

use crate::{
    JobHandle, JobSpec, JobTicket, Session, SessionError, TerrainAssetStore,
    derived_result::{ResultLease, StagedDatabase, StagedEdit, StagedResult, StagedResultAssets},
};
use carto_core::{
    Bbox, Crs, Layer, Project, RasterSource, VectorSource, View,
    command::{Command, CommandError},
    intake::*,
};
pub use carto_data::intake::intake_matrix;
use carto_data::{
    Database,
    intake::{
        FieldPolicy, FrozenIntake, GeometrySelection, IntakeInspection, RasterDisplay,
        RasterSelection, TableSelection,
    },
};
use carto_terrain::TerrainReadControl;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    sync::Arc,
};
use uuid::Uuid;

fn error(e: impl ToString) -> SessionError {
    SessionError::Other(e.to_string())
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LocalSelection {
    pub name: String,
    pub expected_snapshot_sha256: String,
    pub outputs: Vec<IntakeChoice>,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum IntakeChoice {
    Table {
        name: String,
        selection: TableSelection,
    },
    Raster {
        name: String,
        selection: RasterSelection,
    },
}
impl IntakeChoice {
    fn name(&self) -> &str {
        match self {
            Self::Table { name, .. } | Self::Raster { name, .. } => name,
        }
    }
    fn member(&self) -> &str {
        match self {
            Self::Table { selection, .. } => &selection.member,
            Self::Raster { selection, .. } => &selection.member,
        }
    }
}
#[derive(Debug, Serialize, JsonSchema)]
pub struct LocalIntakeReview {
    pub revision: u64,
    pub declaration: LocalIntake,
    pub digest: String,
}
pub struct LocalIntakeCapture {
    lease: Arc<ResultLease>,
    document: carto_core::DocumentId,
    original: PathBuf,
    scratch: PathBuf,
    database: Option<carto_data::DatabaseReadCapture>,
    empty_view: Option<(Crs, View)>,
    pub id: Uuid,
    job: Option<JobHandle>,
}
pub struct InspectedIntake {
    basis: LocalIntakeCapture,
    snapshot: FrozenIntake,
    pub inspection: IntakeInspection,
}
pub struct PreparedIntake {
    basis: LocalIntakeCapture,
    pub review: LocalIntakeReview,
    layers: Vec<Layer>,
    db: Option<StagedDatabase>,
    fit: Option<(View, View)>,
    assets: StagedResultAssets,
}
impl Session {
    pub fn capture_local_intake(
        &self,
        path: &Path,
        scratch: &Path,
        id: Uuid,
        ctl: TerrainReadControl,
    ) -> Result<LocalIntakeCapture, SessionError> {
        self.capture_local_intake_for(path, scratch, id, ctl, false, "data.intake.import")
    }
    pub(crate) fn capture_local_intake_for(
        &self,
        path: &Path,
        scratch: &Path,
        id: Uuid,
        ctl: TerrainReadControl,
        inline: bool,
        operation: &'static str,
    ) -> Result<LocalIntakeCapture, SessionError> {
        if id.is_nil() {
            return Err(error("Missing local intake identity"));
        }
        let lease = Arc::new(self.capture_result_inspection_lease(vec![], ctl.clone())?);
        let stop = lease.clone();
        let spec = JobSpec::import(operation, Default::default())
            .labelled("Import local dataset")
            .on_cancel(move || stop.cancel());
        let spec = if inline { spec.run_inline() } else { spec };
        let job = match self.register_job_with_read_cancellation(spec, ctl.cancellation_token())? {
            JobTicket::New(job) => job,
            JobTicket::Existing(_) => return Err(error("Unexpected prior local intake job")),
        };
        Ok(LocalIntakeCapture {
            document: self.document_id(),
            lease,
            original: path.to_owned(),
            empty_view: self
                .project
                .layers
                .is_empty()
                .then(|| (self.project.crs.clone(), self.project.view.clone())),
            scratch: scratch.to_owned(),
            database: self
                .database()
                .map(Database::capture_read_snapshot)
                .transpose()?,
            id,
            job: Some(job),
        })
    }
    pub(crate) fn local_intake_applied(
        &self,
        id: Uuid,
        choices: &LocalSelection,
        approved: &str,
    ) -> Result<bool, SessionError> {
        let Some(old) = self.project.local_intakes.get(&id) else {
            return Ok(false);
        };
        let signature = digest(choices)?;
        let expected = digest(&(
            self.document_id(),
            id,
            old.reviewed_revision,
            &old.snapshot_sha256,
            &signature,
        ))?;
        if approved != expected
            || old.snapshot_sha256 != choices.expected_snapshot_sha256
            || old.selection_sha256 != signature
        {
            return Err(error(
                "This local intake identity belongs to a different review or selection",
            ));
        }
        Ok(true)
    }
    pub fn inspect_local_intakes(&self) -> Vec<&LocalIntake> {
        self.project.local_intakes.values().collect()
    }
    pub fn commit_local_intake(
        &mut self,
        mut prepared: PreparedIntake,
        expected_digest: &str,
    ) -> Result<Uuid, SessionError> {
        let job = prepared
            .basis
            .job
            .take()
            .ok_or_else(|| error("Local intake was already settled"))?;
        let result = (|| {
            if prepared.review.digest != expected_digest {
                return Err(error(
                    "This approval does not match the prepared local intake",
                ));
            }
            let id = prepared.review.declaration.id;
            if let Some(old) = self.project.local_intakes.get(&id) {
                if old.snapshot_sha256 == prepared.review.declaration.snapshot_sha256
                    && old.selection_sha256 == prepared.review.declaration.selection_sha256
                {
                    return Ok(id);
                }
                return Err(error(
                    "This local intake identity was used for another source or selection",
                ));
            }
            self.publish_staged_command(
                &prepared.basis.lease,
                StagedEdit {
                    database: prepared.db,
                    operation_id: id,
                    command: Box::new(AddLocalIntake {
                        source: prepared.review.declaration,
                        layers: prepared.layers,
                        fit: prepared.fit,
                    }),
                    stage: Box::new(FrozenOriginal),
                    assets: Some(prepared.assets),
                },
                || Ok(()),
                |p| p.local_intakes.contains_key(&id),
            )?;
            Ok(id)
        })();
        let receipt = result
            .as_ref()
            .ok()
            .map(|id| serde_json::json!({"intake_id":id}));
        job.finish(result, vec![], receipt)
    }
}
impl LocalIntakeCapture {
    pub fn job_id(&self) -> Option<&crate::JobId> {
        self.job.as_ref().map(JobHandle::id)
    }
    fn cancelled(&self) -> bool {
        self.lease.control().check_cancelled().is_err()
    }
    pub fn inspect(mut self) -> Result<InspectedIntake, SessionError> {
        let job = self
            .job
            .take()
            .ok_or_else(|| error("Intake was already inspected"))?;
        let result = (|| {
            job.start_unless_cancelled(&|| self.cancelled())?;
            job.progress("Freeze source and sidecars", 0, None);
            let snapshot = FrozenIntake::open(
                &self.original,
                &self.scratch,
                Default::default(),
                &mut || !self.cancelled(),
            )?;
            job.progress("Inspect source schemas", 0, None);
            let inspection = snapshot.inspect(&mut || !self.cancelled())?;
            Ok((snapshot, inspection))
        })();
        match result {
            Ok((snapshot, inspection)) => {
                job.progress("Review source layers and bands", 0, None);
                self.job = Some(job);
                Ok(InspectedIntake {
                    basis: self,
                    snapshot,
                    inspection,
                })
            }
            Err(e) => job.finish(
                Err(if self.cancelled() {
                    SessionError::Cancelled
                } else {
                    e
                }),
                vec![],
                None,
            ),
        }
    }
    pub fn discard(mut self) {
        self.lease.cancel();
        if let Some(job) = self.job.take() {
            let _ = job.finish::<()>(Err(SessionError::Cancelled), vec![], None);
        }
    }
}
struct FrozenOriginal;
impl StagedResult for FrozenOriginal {
    fn commit_stage(&mut self) -> Result<(), SessionError> {
        Ok(())
    }
    fn retain_stage(&mut self) {}
}
#[derive(Debug)]
struct AddLocalIntake {
    source: LocalIntake,
    layers: Vec<Layer>,
    fit: Option<(View, View)>,
}
impl Command for AddLocalIntake {
    fn label(&self) -> String {
        format!("Import {}", self.source.name)
    }
    fn touches_data(&self) -> bool {
        true
    }
    fn apply(&mut self, p: &mut Project) -> Result<(), CommandError> {
        if p.local_intakes.contains_key(&self.source.id)
            || self.layers.iter().any(|l| p.layer(l.id).is_some())
        {
            return Err(CommandError::Other(
                "Local intake or output identity is already present".into(),
            ));
        }
        self.source.validate().map_err(CommandError::Other)?;
        if let Some((before, after)) = &self.fit {
            if !p.layers.is_empty() || &p.view != before {
                return Err(CommandError::Other(
                    "The empty map view changed before intake publication".into(),
                ));
            }
            p.view = after.clone();
        }
        p.local_intakes.insert(self.source.id, self.source.clone());
        p.layers.extend(self.layers.iter().cloned());
        Ok(())
    }
    fn revert(&mut self, p: &mut Project) -> Result<(), CommandError> {
        if p.local_intakes.get(&self.source.id) != Some(&self.source)
            || self.layers.iter().any(|l| p.layer(l.id) != Some(l))
        {
            return Err(CommandError::Other(
                "Local intake outputs changed before Undo".into(),
            ));
        }
        for layer in &self.layers {
            p.detach(layer.id);
        }
        if let Some((before, after)) = &self.fit
            && &p.view == after
        {
            p.view = before.clone();
        }
        p.local_intakes.remove(&self.source.id);
        Ok(())
    }
}
fn valid_name(n: &str) -> bool {
    !n.trim().is_empty() && n.len() <= 256 && !n.chars().any(char::is_control)
}
fn digest(v: &impl Serialize) -> Result<String, SessionError> {
    Ok(format!("{:x}", Sha256::digest(serde_json::to_vec(v)?)))
}
fn crs(value: &carto_data::intake::IntakeCrs, assigned: bool) -> IntakeResolvedCrs {
    IntakeResolvedCrs {
        value: Crs::parse_auth_string(value.authority.as_deref().unwrap_or(&value.wkt)),
        assigned,
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RangeRequest {
    pub member: String,
    pub layer: String,
    pub expected_snapshot_sha256: String,
    pub policy: carto_core::intake::TableReadPolicy,
}
impl InspectedIntake {
    pub fn preview_range(
        &self,
        request: &RangeRequest,
    ) -> Result<carto_data::intake::tabular::RangePreview, SessionError> {
        if request.expected_snapshot_sha256 != self.inspection.snapshot_sha256
            || !self.inspection.datasets.iter().any(|d| {
                d.member == request.member && d.tables.iter().any(|t| t.name == request.layer)
            })
        {
            return Err(error("Choose a table in this exact source snapshot"));
        }
        let control = self.basis.lease.control();
        control.check_cancelled()?;
        let preview = self.snapshot.inspect_tabular_range(
            &request.member,
            &request.layer,
            &request.policy,
            &mut || control.check_cancelled().is_ok(),
        )?;
        control.check_cancelled()?;
        Ok(preview)
    }
    pub fn finish_inspection(mut self) -> Result<IntakeInspection, SessionError> {
        let job = self
            .basis
            .job
            .take()
            .ok_or_else(|| error("Inspection has already settled"))?;
        job.finish(Ok(self.inspection), vec![], None)
    }

    pub fn discard(self) {
        self.basis.discard()
    }
    pub fn prepare(mut self, choices: LocalSelection) -> Result<PreparedIntake, SessionError> {
        let job = self
            .basis
            .job
            .take()
            .ok_or_else(|| error("Intake job already settled"))?;
        let ctl = self.basis.lease.control().clone();
        match self.prepare_actual(&choices, &job) {
            Ok(mut p) => {
                job.progress("Review prepared intake", p.layers.len() as u64, None);
                p.basis.job = Some(job);
                Ok(p)
            }
            Err(e) => job.finish(
                Err(if ctl.check_cancelled().is_err() {
                    SessionError::Cancelled
                } else {
                    e
                }),
                vec![],
                None,
            ),
        }
    }
    fn prepare_actual(
        mut self,
        choices: &LocalSelection,
        job: &JobHandle,
    ) -> Result<PreparedIntake, SessionError> {
        if choices.expected_snapshot_sha256 != self.inspection.snapshot_sha256
            || !valid_name(&choices.name)
            || choices.outputs.is_empty()
            || choices.outputs.len() > 512
        {
            return Err(error(
                "Choose a named, nonempty selection from this exact source inspection",
            ));
        }
        let mut names = BTreeSet::new();
        if choices
            .outputs
            .iter()
            .any(|o| !valid_name(o.name()) || !names.insert(o.name().to_lowercase()))
        {
            return Err(error("Choose distinct, nonempty output names"));
        }
        self.basis.lease.control().check_cancelled()?;
        let needs_database = choices
            .outputs
            .iter()
            .any(|o| matches!(o, IntakeChoice::Table { .. }));
        let db = if needs_database {
            job.progress("Prepare document table storage", 0, None);
            let directory = Arc::new(
                tempfile::Builder::new()
                    .prefix("carto-intake-data-")
                    .tempdir_in(&self.basis.scratch)
                    .map_err(error)?,
            );
            let path = directory.path().join("candidate.duckdb");
            let mut database = match self.basis.database.take() {
                Some(source) => source.copy_to_file(&path, self.basis.lease.control())?,
                None => Database::open(&path)?,
            };
            database.retain_directory(directory);
            Some(database)
        } else {
            None
        };
        let mut assets = StagedResultAssets {
            store: TerrainAssetStore::new_in(&self.basis.scratch)?,
            files: vec![],
        };
        let mut extent: Option<Bbox> = None;
        let mut include = |footprint: Option<Bbox>| {
            if let Some(bounds) = footprint {
                if let Some(all) = &mut extent {
                    all.expand_to_include(&bounds);
                } else {
                    extent = Some(bounds);
                }
            }
        };
        let mut layers = vec![];
        let mut outputs = vec![];
        // Share a single normalized byte budget across every selected layer.
        let mut remaining = carto_data::intake::IntakeLimits::default().total_bytes;
        let generation = Uuid::new_v4();
        for (index, choice) in choices.outputs.iter().enumerate() {
            let dataset = self
                .inspection
                .datasets
                .iter()
                .find(|d| d.member == choice.member())
                .ok_or_else(|| error("Selected member was not inspected"))?;
            let stage_name = format!("Prepare {}", choice.name());
            job.progress(&stage_name, 0, None);
            let ctl = self.basis.lease.control();
            let storage = match choice {
                IntakeChoice::Table { name, selection } => {
                    let original = dataset
                        .tables
                        .iter()
                        .find(|t| t.name == selection.layer)
                        .ok_or_else(|| error("Selected table has no admitted schema"))?;
                    let selected_schema;
                    let preview = if let Some(policy) = &selection.read_policy {
                        selected_schema = self.snapshot.inspect_tabular_range(
                            &selection.member,
                            &selection.layer,
                            policy,
                            &mut || ctl.check_cancelled().is_ok(),
                        )?;
                        &selected_schema.table
                    } else {
                        original
                    };
                    let out = self.snapshot.prepare_table_bounded(
                        selection,
                        &self.basis.scratch,
                        remaining,
                        &mut |n| {
                            if n.is_multiple_of(128) {
                                job.progress(&stage_name, n, preview.feature_count);
                            }
                            ctl.check_cancelled().is_ok()
                        },
                    )?;
                    remaining = remaining
                        .checked_sub(std::fs::metadata(out.path()).map_err(error)?.len())
                        .ok_or_else(|| {
                            error("Selected tables exceed the shared output byte budget")
                        })?;
                    let database = db
                        .as_ref()
                        .ok_or_else(|| error("Missing private document database"))?;
                    let table = table_name(generation, index);
                    let schema = out.copy_into_cancellable(database, &table, ctl)?;
                    let fields: Vec<IntakeField> = out
                        .manifest
                        .fields
                        .iter()
                        .map(|f| {
                            let source = preview
                                .fields
                                .iter()
                                .find(|v| v.name == f.name)
                                .ok_or_else(|| error("Selected source field lost its schema"))?;
                            let saved =
                                schema.iter().find(|v| v.name == f.name).ok_or_else(|| {
                                    error("Selected attribute was lost in document storage")
                                })?;
                            Ok(IntakeField {
                                name: f.name.clone(),
                                source_type: source.data_type.clone(),
                                saved_type: saved.data_type.clone(),
                                converted_to_text: f.policy == FieldPolicy::Text,
                            })
                        })
                        .collect::<Result<_, SessionError>>()?;
                    let spatial = match (&out.manifest.geometry, &out.manifest.source_crs) {
                        (Some(column), Some(srs)) => {
                            let resolved = crs(srs, selection.missing_crs.is_some());
                            if let Some((target, _)) = &self.basis.empty_view {
                                include(database.extent_transformed(
                                    &table,
                                    column,
                                    &resolved.value.to_auth_string(),
                                    &target.to_auth_string(),
                                )?);
                            }
                            let types = database.geometry_types(&table, column)?;
                            let types = types.iter().map(String::as_str).collect::<Vec<_>>();
                            let cols = schema.iter().map(|c| c.name.as_str()).collect::<Vec<_>>();
                            let style =
                                crate::library::default_style_for(name, &types, column, &cols);
                            let layer = Layer::vector(
                                name,
                                VectorSource::Table {
                                    table: table.clone(),
                                    geometry_column: column.clone(),
                                    crs: resolved.value.clone(),
                                    derived: None,
                                },
                                style,
                            );
                            let id = layer.id;
                            layers.push(layer);
                            Some(IntakeSpatialColumn {
                                layer_id: id,
                                column: column.clone(),
                                crs: resolved,
                            })
                        }
                        (None, None) => None,
                        _ => return Err(error("Invalid geometry and CRS combination")),
                    };
                    let mapping = match &selection.geometry {
                        GeometrySelection::Declared => IntakeGeometryPolicy::Declared,
                        GeometrySelection::AttributeTable => IntakeGeometryPolicy::AttributeTable,
                        GeometrySelection::Xy { x, y } => IntakeGeometryPolicy::Xy {
                            x: x.clone(),
                            y: y.clone(),
                        },
                    };
                    let read_baseline = if selection.read_policy.is_some() {
                        let field = fields
                            .first()
                            .map(|f| f.name.as_str())
                            .or_else(|| spatial.as_ref().map(|s| s.column.as_str()))
                            .ok_or_else(|| error("The source table has no physical fields"))?;
                        let _interrupt = database.join_interrupt(ctl)?;
                        Some(database.intake_read_baseline(&table, field)?)
                    } else {
                        None
                    };
                    LocalIntakeStorage::Table {
                        read_baseline,
                        source_table: selection.layer.clone(),
                        read_policy: selection.read_policy.clone(),
                        table,
                        rows: out.manifest.rows,
                        fields,
                        mapping,
                        spatial,
                    }
                }
                IntakeChoice::Raster { name, selection } => {
                    if dataset.raster.is_none() {
                        return Err(error("Selected raster has no admitted inspection"));
                    }
                    let out = self.snapshot.prepare_raster_bounded(
                        selection,
                        &self.basis.scratch,
                        remaining,
                        &mut |n| {
                            job.progress(&stage_name, (n * 1000.) as u64, Some(1000));
                            ctl.check_cancelled().is_ok()
                        },
                    )?;
                    remaining = remaining
                        .checked_sub(out.manifest.uncompressed_bytes)
                        .ok_or_else(|| {
                            error("Selected rasters exceed the shared output byte budget")
                        })?;
                    if let Some((target, _)) = &self.basis.empty_view {
                        include(
                            carto_data::raster_info(&out.path())?
                                .extent_in(&target.to_auth_string()),
                        );
                    }
                    let file = assets.store.import_intake_raster(&out.path(), ctl)?;
                    let layer = Layer::raster(
                        name,
                        RasterSource::File {
                            path: file.path.clone().into(),
                            managed: Some(file.clone()),
                        },
                        Default::default(),
                    );
                    let id = layer.id;
                    layers.push(layer);
                    assets.files.push(file.clone());
                    LocalIntakeStorage::Raster {
                        layer_id: id,
                        file,
                        source_bands: out.manifest.bands,
                        numeric_band_display: selection.display == RasterDisplay::NumericBands,
                        size: out.manifest.size,
                        transform: out.manifest.transform,
                        crs: crs(&out.manifest.crs, selection.missing_crs.is_some()),
                    }
                }
            };
            outputs.push(LocalIntakeOutput {
                member: choice.member().into(),
                name: choice.name().into(),
                driver: dataset.driver.clone(),
                storage,
            });
        }
        let declaration = LocalIntake {
            id: self.basis.id,
            generation,
            reviewed_revision: self.basis.lease.revision(),
            version: 1,
            gdal_version: carto_data::intake::intake_matrix().gdal_version,
            name: choices.name.clone(),
            container: self.inspection.container,
            members: self.inspection.members,
            snapshot_sha256: self.inspection.snapshot_sha256,
            selection_sha256: digest(choices)?,
            outputs,
        };
        declaration.validate().map_err(error)?;
        let db = db
            .map(|database| {
                Ok::<_, SessionError>(StagedDatabase {
                    linked: database.try_clone()?,
                    database,
                })
            })
            .transpose()?;
        let revision = self.basis.lease.revision();
        // The request/source and inspected revision determine acceptance.
        // Ephemeral generation and layer UUIDs vary between CLI processes.
        let approval = digest(&(
            self.basis.document,
            self.basis.id,
            revision,
            &declaration.snapshot_sha256,
            &declaration.selection_sha256,
        ))?;
        self.basis.lease.control().check_cancelled()?;
        let fit = self.basis.empty_view.as_ref().and_then(|(_, before)| {
            let bounds = extent?.padded(0.05);
            bounds.is_valid().then(|| {
                (
                    before.clone(),
                    View {
                        extent: bounds,
                        ..before.clone()
                    },
                )
            })
        });
        Ok(PreparedIntake {
            fit,
            basis: self.basis,
            review: LocalIntakeReview {
                revision,
                declaration,
                digest: approval,
            },
            db,
            layers,
            assets,
        })
    }
}
impl PreparedIntake {
    pub fn finish_review(mut self) -> Result<LocalIntakeReview, SessionError> {
        let job = self
            .basis
            .job
            .take()
            .ok_or_else(|| error("Intake preview has already settled"))?;
        job.finish(Ok(self.review), vec![], None)
    }

    pub fn discard(self) {
        self.basis.discard()
    }
}

#[cfg(test)]
mod tests;

#[derive(JsonSchema)]
#[allow(dead_code)]
struct LocalIntakeSchemas {
    refresh_request: TableRefreshRequest,
    refresh_report: TableRefreshReport,
    join_request: crate::joins::TableJoinRequest,
    join_review: crate::joins::TableJoinReview,
    range: RangeRequest,
    cell_preview: carto_data::intake::tabular::RangePreview,
    matrix: carto_data::intake::IntakeMatrix,
    inspection: IntakeInspection,
    selection: LocalSelection,
    review: LocalIntakeReview,
    record: LocalIntake,
}
pub(crate) fn schema_file_contents() -> String {
    let schema = schemars::generate::SchemaSettings::draft2020_12()
        .into_generator()
        .into_root_schema_for::<LocalIntakeSchemas>();
    let mut json = serde_json::to_string_pretty(&schema).expect("local intake schema serializes");
    json.push('\n');
    json
}
