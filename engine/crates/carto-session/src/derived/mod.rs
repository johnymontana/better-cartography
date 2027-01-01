//! Finite, materialized vector results. Capture is cheap and can be moved to
//! a worker. A preview owns a private database transaction, never a public
//! layer. All clients publish through the same history and cancellation gates.
pub mod coverage;
pub mod editable;
mod geometry;
#[cfg(test)]
mod sample_tests;
pub use geometry::GeometryCapture;
mod publication;
mod receipt;
#[cfg(test)]
mod spatial_tests;
#[cfg(test)]
mod tests;
mod types;

pub(crate) use types::schema_file_contents;
pub use types::*;

use std::sync::{
    Arc, OnceLock,
    atomic::{AtomicBool, Ordering},
};

use carto_core::command::CommitControl;
use carto_core::derived::{
    DerivedDescriptor, DerivedRecipe, GENERATION_PREFIX, MAX_DERIVED_BYTES, MAX_SELECTED_KEYS,
};
use carto_core::feature_override::validate_key;
use carto_core::{Layer, LayerId, LayerKind, Project, VectorSource};
use carto_data::Database;
use carto_data::derived_vector::{
    PreparedDerivedVector,
    extract::{
        ExtractComparison, ExtractInput, VectorTask,
        process::{ProcessSources, validate_crs},
    },
};
use carto_terrain::TerrainReadControl;
use uuid::Uuid;

use crate::{JobHandle, JobRequest, JobSpec, JobTicket, Session, SessionError};

fn invalid(reason: impl Into<String>) -> SessionError {
    SessionError::Other(reason.into())
}

fn check_cancel(cancel: &AtomicBool) -> Result<(), SessionError> {
    if cancel.load(Ordering::Acquire) {
        Err(SessionError::Cancelled)
    } else {
        Ok(())
    }
}

fn extract_input(layer: &Layer, key: &str) -> Result<ExtractInput, SessionError> {
    let LayerKind::Vector {
        source:
            VectorSource::Table {
                table,
                geometry_column,
                derived: None,
                ..
            },
        ..
    } = &layer.kind
    else {
        return Err(invalid("Extract requires an imported vector layer"));
    };
    Ok(ExtractInput {
        table: table.clone(),
        geometry: geometry_column.clone(),
        key: key.to_owned(),
    })
}

fn source_layer(project: &Project, id: LayerId) -> Result<&Layer, SessionError> {
    let source = project
        .layer(id)
        .ok_or_else(|| SessionError::LayerNotFound(id.to_string()))?;
    if source
        .derived_result
        .as_ref()
        .is_some_and(|d| !matches!(d.recipe, DerivedRecipe::MakeValidV1 { .. }))
    {
        return Err(invalid(
            "Choose an imported source. Chaining derived results is unsupported",
        ));
    }
    Ok(source)
}

fn source_crs(layer: &Layer) -> Result<String, SessionError> {
    match &layer.kind {
        LayerKind::Vector {
            source: VectorSource::Table { crs, .. },
            ..
        } => Ok(crs.to_auth_string()),
        _ => Err(invalid("Extract requires a vector table with a known CRS")),
    }
}

impl DerivedRequest {
    fn saved(layer: &Layer, descriptor: &DerivedDescriptor) -> Self {
        let (source, key_column, keys) = descriptor.recipe.input();
        Self {
            source,
            key_column: key_column.to_owned(),
            keys: keys.map(<[String]>::to_vec),
            repair: matches!(descriptor.recipe, DerivedRecipe::MakeValidV1 { .. }),
            process: descriptor.recipe.process().cloned(),
            sample: descriptor.recipe.sample().map(|s| s.options.clone()),
            name: layer.name.clone(),
            replace: Some(layer.id),
        }
    }

    fn validate(&mut self, project: &Project) -> Result<(), SessionError> {
        if self.name.trim().is_empty()
            || self.name.len() > 256
            || self.name.chars().any(char::is_control)
        {
            return Err(invalid("Enter a result name of 1 to 256 printable bytes"));
        }
        validate_key(&self.key_column, false).map_err(invalid)?;
        if let Some(keys) = &mut self.keys {
            if keys.is_empty() || keys.len() > MAX_SELECTED_KEYS {
                return Err(invalid(
                    "Select 1 to 4096 unique feature keys or choose all features",
                ));
            }
            for key in keys.iter() {
                validate_key(key, false).map_err(invalid)?;
            }
            keys.sort_unstable();
            if keys.windows(2).any(|pair| pair[0] == pair[1]) {
                return Err(invalid("The selection contains duplicate feature keys"));
            }
        }
        let primary = source_layer(project, self.source)?;
        if let Some(options) = &self.sample {
            options.validate().map_err(invalid)?;
            if self.repair || self.process.is_some() || options.raster == self.source {
                return Err(invalid(
                    "Choose a point layer and a separate raster. Review geometry edits and spatial operations separately.",
                ));
            }
        }
        if let Some(process) = &self.process {
            if self.repair {
                return Err(invalid(
                    "Review repairs separately before spatial processing",
                ));
            }
            process.validate(self.source).map_err(invalid)?;
            if let Some(other) = process.operation.other() {
                source_layer(project, other.layer)?;
            }
        } else if primary.derived_result.is_some() {
            return Err(invalid(
                "Choose an imported source or a projected operation",
            ));
        }
        if let Some(id) = self.replace {
            let layer = project
                .layer(id)
                .ok_or_else(|| SessionError::LayerNotFound(id.to_string()))?;
            let descriptor = layer
                .derived_result
                .as_ref()
                .ok_or_else(|| invalid("Only a saved extract can be rerun"))?;
            descriptor.validate_for(layer).map_err(invalid)?;
            if matches!(descriptor.recipe, DerivedRecipe::EditableV1 { .. }) {
                return Err(invalid(
                    "Editable forks are changed only by reviewed geographic edits.",
                ));
            }
            if *self != Self::saved(layer, descriptor) {
                return Err(invalid(
                    "Rerun the saved recipe unchanged or create a separate result",
                ));
            }
        }
        Ok(())
    }
}

/// Stage on the worker connection. The session is not held while reading,
/// hashing or building the new index.
pub struct DerivedCapture {
    request: DerivedRequest,
    project: Project,
    db: Database,
    data_revision: u64,
    incarnation: String,
    job: JobHandle,
    worker_cancel: Arc<OnceLock<Arc<AtomicBool>>>,
    raster: Option<crate::raster_prepare::Input>,
    control: CommitControl,
}

pub struct PreparedDerived {
    generation: PreparedDerivedVector<ExtractComparison>,
    raster_stamp: Option<std::fs::Metadata>,
    report: DerivedReport,
    layer: Layer,
    data_revision: u64,
    incarnation: String,
    cancel: Arc<AtomicBool>,
}

impl PreparedDerived {
    pub fn report(&self) -> &DerivedReport {
        &self.report
    }
}

impl DerivedCapture {
    pub fn prepare(self, cancel: Arc<AtomicBool>) -> Result<PreparedDerived, SessionError> {
        let Self {
            request,
            project,
            db,
            data_revision,
            incarnation,
            job,
            worker_cancel,
            raster,
            control,
        } = self;
        let _ = worker_cancel.set(Arc::clone(&cancel));
        let run = || {
            job.start_unless_cancelled(&|| cancel.load(Ordering::Acquire))?;
            control.check()?;
            check_cancel(&cancel)?;
            job.progress("Inspecting source keys", 0, Some(3));
            let input =
                extract_input(source_layer(&project, request.source)?, &request.key_column)?;
            let previous = request
                .replace
                .and_then(|id| project.layer(id))
                .map(|layer| {
                    extract_input(
                        layer,
                        if request.process.is_some() {
                            carto_core::derived::process::RESULT_KEY
                        } else {
                            &request.key_column
                        },
                    )
                })
                .transpose()?;
            let read =
                TerrainReadControl::with_cancellation(MAX_DERIVED_BYTES, Arc::clone(&cancel))?;
            let table = format!("{GENERATION_PREFIX}{}", Uuid::new_v4().simple());
            let mut raster_stamp = None;
            let task = if let Some(options) = &request.sample {
                job.progress("Reading the selected raster band", 1, Some(3));
                let LayerKind::Vector {
                    source: VectorSource::Table { crs, .. },
                    ..
                } = &source_layer(&project, request.source)?.kind
                else {
                    return Err(invalid("A point layer is required"));
                };
                let raster = raster
                    .as_ref()
                    .ok_or_else(|| invalid("Missing raster source"))?;
                let (raster_sha256, state) = raster.identify(&cancel)?;
                raster_stamp = Some(state);
                VectorTask::Sample(
                    carto_data::derived_vector::extract::sampling::SampleSources {
                        options,
                        path: &raster.path,
                        point_crs: crs.clone(),
                        raster_sha256,
                    },
                )
            } else if let Some(spec) = &request.process {
                let primary_crs = source_crs(source_layer(&project, request.source)?)?;
                let other = if let Some(other) = spec.operation.other() {
                    let layer = source_layer(&project, other.layer)?;
                    Some((extract_input(layer, &other.key_column)?, source_crs(layer)?))
                } else {
                    None
                };
                job.progress("Computing projected features", 1, Some(3));
                VectorTask::Process(ProcessSources {
                    spec,
                    primary_crs,
                    other,
                })
            } else if request.repair {
                VectorTask::Repair
            } else {
                VectorTask::Extract
            };
            let generation = input.prepare(
                db,
                table,
                request.keys.as_deref(),
                previous.as_ref(),
                task,
                &read,
            )?;
            check_cancel(&cancel)?;
            if let (Some(raster), Some(before)) = (&raster, &raster_stamp)
                && !crate::terrain_assets::same_file_state(
                    before,
                    &crate::raster_prepare::stamp(&raster.path)?,
                )
            {
                return Err(invalid(
                    "The raster changed while sampling. Prepare a fresh preview.",
                ));
            }
            job.progress("Comparing result generations", 2, Some(3));
            let (report, layer) = receipt::review(project, request, &generation)?;
            check_cancel(&cancel)?;
            job.progress("Ready for review", 3, Some(3));
            Ok(PreparedDerived {
                generation,
                raster_stamp,
                report,
                layer,
                data_revision,
                incarnation,
                cancel: Arc::clone(&cancel),
            })
        };
        let result = run();
        // DuckDB reports an interrupt as a query error. Surface cancellation
        // consistently, including when stopped before worker admission.
        let result = check_cancel(&cancel).and(result);
        job.finish(result, vec![], None)
    }
}

fn results(project: &Project) -> Vec<(&Layer, &DerivedDescriptor)> {
    fn visit<'a>(layers: &'a [Layer], out: &mut Vec<(&'a Layer, &'a DerivedDescriptor)>) {
        for layer in layers {
            if let Some(descriptor) = &layer.derived_result
                && !matches!(descriptor.recipe, DerivedRecipe::EditableV1 { .. })
            {
                out.push((layer, descriptor));
            }
            if let Some(children) = layer.children() {
                visit(children, out);
            }
        }
    }
    let mut out = Vec::new();
    visit(&project.layers, &mut out);
    out
}

impl Session {
    /// Suggest a local CRS for the full source extent.
    pub fn suggest_spatial_crs(
        &self,
        id: LayerId,
        key_column: &str,
    ) -> Result<SpatialProjection, SessionError> {
        validate_key(key_column, false).map_err(invalid)?;
        let layer = source_layer(&self.project, id)?;
        let input = extract_input(layer, key_column)?;
        Ok(
            carto_data::derived_vector::extract::process::distance::suggest(
                self.database().ok_or(SessionError::NoDatabase)?,
                &input,
                &source_crs(layer)?,
            )?,
        )
    }

    /// Check schema and cardinality without materializing a feature or index.
    pub fn derived_estimate(
        &self,
        mut request: DerivedRequest,
    ) -> Result<DerivedEstimate, SessionError> {
        request.validate(&self.project)?;
        let layer = source_layer(&self.project, request.source)?;
        let plan = extract_input(layer, &request.key_column)?
            .estimate(self.database().ok_or(SessionError::NoDatabase)?)?;
        let mut maximum_rows = request
            .keys
            .as_ref()
            .map_or(plan.rows, |keys| plan.rows.min(keys.len() as u64));
        if request.repair && maximum_rows > carto_data::derived_vector::extract::geometry::MAX_ROWS
        {
            return Err(invalid("Select at most 4,096 features for a repair"));
        }
        if let Some(options) = &request.sample {
            if maximum_rows == 0
                || maximum_rows > carto_core::raster_sampling::MAX_SAMPLE_ROWS as u64
            {
                return Err(invalid("Choose 1 to 4096 point features"));
            }
            if plan.columns.len() + 3 > carto_core::derived::MAX_DERIVED_COLUMNS {
                return Err(invalid("Reserve three fields within the 128-column limit"));
            }
            options.fields(&plan.columns).map_err(invalid)?;
            let raster = self.raster_input(options.raster)?;
            if raster
                .bands
                .get(options.band as usize - 1)
                .is_none_or(|b| b.alpha)
            {
                return Err(invalid("Choose an existing non-alpha band"));
            }
        }
        let mut crs = source_crs(layer)?;
        if let Some(spec) = &request.process {
            validate_crs(spec)?;
            if matches!(
                spec.operation,
                SpatialOperation::Buffer { .. }
                    | SpatialOperation::Measure { .. }
                    | SpatialOperation::NearestJoin { .. }
                    | SpatialOperation::Nearest { .. }
            ) && maximum_rows > 256
            {
                return Err(invalid(
                    "Select at most 256 primary features for measurement or buffering",
                ));
            }
            crs = spec.crs().to_auth_string();
            if let Some(other) = spec.operation.other() {
                let layer = source_layer(&self.project, other.layer)?;
                let right = extract_input(layer, &other.key_column)?
                    .estimate(self.database().ok_or(SessionError::NoDatabase)?)?;
                maximum_rows = match spec.operation {
                    SpatialOperation::ByLocation {
                        output: LocationOutput::OneToMany { .. },
                        ..
                    } => maximum_rows.saturating_mul(right.rows.max(1)),
                    SpatialOperation::Intersect { .. } => maximum_rows.saturating_mul(right.rows),
                    SpatialOperation::Merge { .. } => maximum_rows + right.rows,
                    _ => maximum_rows,
                };
            }
            maximum_rows = maximum_rows.min(4096);
        }
        Ok(DerivedEstimate {
            source_rows: plan.rows,
            maximum_rows,
            max_output_bytes: MAX_DERIVED_BYTES,
            crs,
            columns: plan.candidates,
        })
    }

    pub fn capture_derived(
        &self,
        mut request: DerivedRequest,
    ) -> Result<DerivedCapture, SessionError> {
        request.validate(&self.project)?;
        self.check_unlocked(request.source)?;
        let raster = request
            .sample
            .as_ref()
            .map(|options| {
                self.check_unlocked(options.raster)?;
                self.preparation_input(options.raster)
            })
            .transpose()?;
        if let Some(other) = request.process.as_ref().and_then(|p| p.operation.other()) {
            self.check_unlocked(other.layer)?;
        }
        if let Some(id) = request.replace {
            self.check_unlocked(id)?;
        }
        let db = self
            .database()
            .ok_or(SessionError::NoDatabase)?
            .try_clone()?;
        let worker_cancel = Arc::new(OnceLock::<Arc<AtomicBool>>::new());
        let control = CommitControl::default();
        let stop = control.clone();
        let token = Arc::clone(&worker_cancel);
        let spec = JobSpec::import("data.derived.preview", JobRequest::default())
            .labelled(if request.sample.is_some() {
                "Preview point samples"
            } else if request.process.is_some() {
                "Prepare spatial result"
            } else if request.repair {
                "Preview geometry repair"
            } else {
                "Prepare vector extract"
            })
            .for_layer(request.source)
            .run_inline()
            .on_cancel(move || {
                stop.stop();
                if let Some(cancel) = token.get() {
                    cancel.store(true, Ordering::Release);
                }
            });
        let JobTicket::New(job) = self.register_job(spec)? else {
            return Err(invalid("The extract preview could not be registered"));
        };
        Ok(DerivedCapture {
            request,
            project: self.project.clone(),
            db,
            data_revision: self.data_revision,
            incarnation: self.agent_document_control().incarnation_id().to_string(),
            job,
            worker_cancel,
            raster,
            control,
        })
    }

    pub fn derived_prepare(&self, request: DerivedRequest) -> Result<DerivedReport, SessionError> {
        self.derived_prepare_with_cancel(request, Arc::default())
    }

    pub fn derived_prepare_with_cancel(
        &self,
        request: DerivedRequest,
        cancel: Arc<AtomicBool>,
    ) -> Result<DerivedReport, SessionError> {
        Ok(self.capture_derived(request)?.prepare(cancel)?.report)
    }

    pub fn derived_apply(
        &mut self,
        receipt: &DerivedReport,
    ) -> Result<DerivedResult, SessionError> {
        self.derived_apply_with_cancel(receipt, Arc::default())
    }

    /// CLI and agent rebuild the reviewed transaction and verify every field.
    /// A successful retry resolves to the same layer without reopening history.
    pub fn derived_apply_with_cancel(
        &mut self,
        receipt: &DerivedReport,
        cancel: Arc<AtomicBool>,
    ) -> Result<DerivedResult, SessionError> {
        check_cancel(&cancel)?;
        if let Some(applied) = self.committed_extract(receipt)? {
            return Ok(applied);
        }
        if receipt.revision != self.revision() {
            return Err(SessionError::StaleRevision {
                expected: receipt.revision,
                actual: self.revision(),
            });
        }
        let prepared = self
            .capture_derived(receipt.request.clone())?
            .prepare(cancel)?;
        if prepared.report() != receipt {
            return Err(invalid(
                "The extract or its sources changed. Review a new preview",
            ));
        }
        self.insert_derived(prepared)
    }

    fn committed_extract(
        &self,
        receipt: &DerivedReport,
    ) -> Result<Option<DerivedResult>, SessionError> {
        if receipt.document_id != self.document_id()
            || receipt.operation_id != receipt::operation_id(receipt)?
        {
            return Err(invalid(
                "The reviewed receipt was changed or belongs to another document",
            ));
        }
        Ok(results(&self.project)
            .into_iter()
            .find(|(_, d)| d.operation_id == receipt.operation_id)
            .map(|(layer, _)| DerivedResult {
                layer: layer.id,
                report: receipt.clone(),
            }))
    }

    /// Re-evaluate inputs on demand. Losing a source never removes a saved
    /// generation. Its snapshot remains inspectable even when reruns cannot run.
    pub fn derived_list(&self) -> Result<Vec<DerivedStatus>, SessionError> {
        let read = TerrainReadControl::with_cancellation(MAX_DERIVED_BYTES, Arc::default())?;
        let mut inspected = std::collections::BTreeMap::new();
        let mut rasters = std::collections::BTreeMap::new();
        let mut statuses = vec![];
        for (layer, descriptor) in results(&self.project) {
            let request = DerivedRequest::saved(layer, descriptor);
            let mut warnings = descriptor.warnings.clone();
            let mut parents = Vec::new();
            let mut changed = |id: LayerId, key: &str, expected: &str| {
                let current = inspected
                    .entry((id.to_string(), key.to_owned()))
                    .or_insert_with(|| {
                        let source = source_layer(&self.project, id)?;
                        let input = extract_input(source, key)?;
                        let snapshot = input
                            .snapshot(self.database().ok_or(SessionError::NoDatabase)?, &read)?;
                        receipt::source_snapshot(source, &snapshot)
                    });
                let different = match &*current {
                    Ok(snapshot) => snapshot != expected,
                    Err(e) => {
                        warnings.push(format!("Cannot verify source {id}. {e}"));
                        true
                    }
                };
                parents.push(DerivedParentSnapshot {
                    layer: id,
                    saved: expected.to_owned(),
                    current: current.as_ref().ok().cloned(),
                    changed: different,
                });
                different
            };
            let mut stale = changed(
                request.source,
                &request.key_column,
                &descriptor.source_snapshot,
            );
            if let DerivedRecipe::ProcessV1 {
                process,
                other_snapshot: Some(digest),
                ..
            } = &descriptor.recipe
                && let Some(other) = process.operation.other()
            {
                stale |= changed(other.layer, &other.key_column, digest);
            }
            if let Some(sample) = descriptor.recipe.sample() {
                let id = sample.options.raster;
                let current = rasters.entry(id).or_insert_with(|| {
                    let input = self.preparation_input(id)?;
                    let facts = carto_data::raster_preparation::inspect(&input.path)?;
                    let (hash, _) = input.identify(read.cancellation_token())?;
                    Ok::<_, SessionError>((facts, hash))
                });
                let different = match &*current {
                    Ok((facts, hash)) => *facts != sample.input || *hash != sample.raster_sha256,
                    Err(error) => {
                        warnings.push(format!("Cannot verify raster. {error}"));
                        true
                    }
                };
                parents.push(DerivedParentSnapshot {
                    layer: id,
                    saved: sample.raster_sha256.clone(),
                    current: current.as_ref().ok().map(|(_, hash)| hash.clone()),
                    changed: different,
                });
                stale |= different;
            }
            statuses.push(DerivedStatus {
                parents,
                layer: layer.id,
                sample: descriptor.recipe.sample().cloned(),
                request,
                stale,
                rows: descriptor.rows,
                warnings,
                snapshot: descriptor.source_snapshot.clone(),
                crs: descriptor.crs.clone(),
                version: descriptor.version,
            });
        }
        Ok(statuses)
    }
}
