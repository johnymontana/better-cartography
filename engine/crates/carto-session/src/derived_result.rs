//! Shared bounded jobs and versioned physical results. Only a finite typed
//! recipe enters the document. Preview state belongs to the invoking host.
use crate::{
    DataVersion, JobHandle, JobKind, JobRecord, JobRequest, JobSpec, JobTicket, Session,
    SessionError, terrain::TerrainJobLease,
};
pub use carto_core::derived::*;
use carto_core::{
    Layer, LayerId, LayerKind, VectorSource, command::CommitControl, measurement::MeasurementPolicy,
};
pub use carto_data::derived_result::{ExtractDelta, ExtractEstimate};
use carto_data::{
    Database,
    derived_result::{ExtractSpec, PreparedExtract, prepare_extract},
};
use carto_terrain::TerrainReadControl;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{collections::BTreeSet, sync::Arc};

mod inspection;
mod points;
pub use points::*;
pub(crate) mod invocation;
mod publication;
pub use inspection::*;
pub use publication::{StagedEdit, StagedResult, StagedResultAssets};

fn error(s: impl ToString) -> SessionError {
    SessionError::Other(s.to_string())
}

pub struct ResultLease {
    capture: TerrainJobLease,
    gate: Arc<CommitControl>,
    revision: u64,
    version: Option<DataVersion>,
    sources: Vec<LayerId>,
}
impl ResultLease {
    pub fn check(&self, s: &Session) -> Result<(), SessionError> {
        self.capture.check_session(s)?;
        self.gate.check()?;
        if s.revision() != self.revision || s.vector_import_version() != self.version {
            return Err(error(
                "The document changed after this preview; prepare it again",
            ));
        }
        for id in &self.sources {
            s.check_unlocked(*id)?
        }
        Ok(())
    }
    pub fn control(&self) -> &TerrainReadControl {
        &self.capture.control
    }
    pub fn revision(&self) -> u64 {
        self.revision
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ExtractResultRequest {
    /// A fresh UUID per intended change; retries reuse this ID and the identical request.
    pub operation_id: ResultId,
    pub source: LayerId,
    pub name: String,
    pub key_column: String,
    pub selection: DerivedSelection,
    /// None creates a new independent result. A refresh leaves the old
    /// generation intact unless the user accepts the preview.
    pub replace: Option<ResultId>,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ResultReceipt {
    pub result_id: ResultId,
    pub operation_id: ResultId,
}
#[allow(clippy::large_enum_variant)]
pub enum BeginExtract {
    New(ExtractSnapshot),
    Existing(JobRecord),
    Applied(ResultReceipt),
}
pub struct ExtractSnapshot {
    lease: ResultLease,
    job: Option<JobHandle>,
    db: Option<Database>,
    request: ExtractResultRequest,
    signature: String,
    sampling: Option<points::SamplingWork>,
    source: Layer,
    previous: Option<DerivedResult>,
    destination: Option<Layer>,
    measurement: MeasurementPolicy,
    parent_result: Option<ResultId>,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ExtractPreview {
    pub result: DerivedResult,
    pub estimate: ExtractEstimate,
    pub delta: ExtractDelta,
    pub schema_changed: bool,
    pub source_changed: bool,
    pub requires_review: bool,
    pub revision: u64,
    /// A deterministic acceptance token for CLI/agent prepare and commit in different processes.
    pub preview_digest: String,
}
pub struct PreparedResult {
    snapshot: ExtractSnapshot,
    stage: PreparedExtract,
    sampled: Option<(
        carto_data::raster_samples::SampleSourceStamp,
        Option<StagedResultAssets>,
    )>,
    preview: ExtractPreview,
    output: Layer,
}
impl PreparedResult {
    pub fn preview(&self) -> &ExtractPreview {
        &self.preview
    }
    pub fn finish_preview(mut self) -> Result<ExtractPreview, SessionError> {
        self.snapshot.lease.capture.check()?;
        let preview = self.preview.clone();
        let value = serde_json::json!({"preview_digest":preview.preview_digest, "published":false,"records":self.stage.output_rows});
        let job = self
            .snapshot
            .job
            .take()
            .ok_or_else(|| error("Missing preparation job"))?;
        job.finish(Ok(preview), Vec::new(), Some(value))
    }
    pub fn discard(mut self) -> Result<(), SessionError> {
        self.snapshot.lease.gate.stop();
        self.snapshot.lease.capture.control.cancel();
        if let Some(job) = self.snapshot.job.take() {
            let _ = job.finish::<()>(Err(SessionError::Cancelled), Vec::new(), None);
        }
        Ok(())
    }
}
pub(crate) fn signature(value: &impl Serialize) -> Result<String, SessionError> {
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(value).map_err(error)?)
    ))
}
impl Session {
    pub fn capture_result_lease(
        &self,
        sources: Vec<LayerId>,
        control: TerrainReadControl,
    ) -> Result<ResultLease, SessionError> {
        for id in &sources {
            self.check_unlocked(*id)?;
        }
        Ok(ResultLease {
            capture: self.terrain_job(control)?,
            gate: self.agent_document_control().native_commit_control()?,
            revision: self.revision(),
            version: self.vector_import_version(),
            sources,
        })
    }
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn register_analysis_job(
        &self,
        lease: &ResultLease,
        source: LayerId,
        run: ResultId,
        sig: &str,
        operations: [&'static str; 2],
        label: String,
        preview_only: bool,
        inline: bool,
    ) -> Result<JobTicket, SessionError> {
        let gate = lease.gate.clone();
        let control = lease.control();
        let cancel = control.clone();
        // Include the request digest in the registration and refuse conflicting live requests under the same identity.
        let key = if preview_only {
            format!("preview:{}:{}", run, ResultId::new_v4())
        } else {
            format!("derived:{}:{sig}", run)
        };
        let prefix = format!("derived:{}:", run);
        if self.jobs().list().iter().any(|r| {
            r.idempotency_key
                .as_ref()
                .is_some_and(|s| s.starts_with(&prefix) && s != &key)
        }) {
            return Err(error("This operation ID was used for different parameters"));
        }
        let mut spec = JobSpec::import(
            if preview_only {
                operations[0]
            } else {
                operations[1]
            },
            JobRequest {
                idempotency_key: Some(key),
                label: None,
            },
        )
        .labelled(label)
        .for_layer(source)
        .on_cancel(move || {
            gate.stop();
            cancel.cancel()
        });
        spec.kind = JobKind::Analysis;
        if inline {
            spec = spec.run_inline();
        }
        self.register_job_with_read_cancellation(spec, control.cancellation_token())
    }
    pub fn begin_extract_result(
        &self,
        request: ExtractResultRequest,
    ) -> Result<BeginExtract, SessionError> {
        self.begin_extract_for(request, false, false)
    }
    pub(crate) fn begin_extract_for(
        &self,
        request: ExtractResultRequest,
        preview_only: bool,
        inline: bool,
    ) -> Result<BeginExtract, SessionError> {
        self.begin_vector_result(request, None, preview_only, inline)
    }
    fn begin_vector_result(
        &self,
        request: ExtractResultRequest,
        sample: Option<SamplePointsRequest>,
        preview_only: bool,
        inline: bool,
    ) -> Result<BeginExtract, SessionError> {
        let sig = match &sample {
            Some(r) => signature(r)?,
            None => signature(&request)?,
        };
        if request.operation_id.is_nil()
            || request.name.trim().is_empty()
            || request.name.len() > 256
            || request.name.chars().any(char::is_control)
        {
            return Err(error("Choose a result name and a valid operation ID"));
        }
        DerivedOperation::ExtractByKeyV1 {
            key_column: request.key_column.clone(),
            selection: request.selection.clone(),
        }
        .validate()
        .map_err(error)?;
        for r in self.project.derived_results.values() {
            if let Some(hash) = r.applied_runs.get(&request.operation_id) {
                if hash != &sig {
                    return Err(error("This operation ID was used for different parameters"));
                }
                return Ok(BeginExtract::Applied(ResultReceipt {
                    result_id: r.id,
                    operation_id: request.operation_id,
                }));
            }
        }
        if sample
            .as_ref()
            .is_some_and(|s| s.expected_revision != self.revision())
        {
            return Err(error(
                "The document changed; inspect the current source before sampling",
            ));
        }
        let source = self
            .project
            .layer(request.source)
            .cloned()
            .ok_or_else(|| error("Select a vector source layer"))?;
        if !matches!(
            source.kind,
            LayerKind::Vector {
                source: VectorSource::Table { .. },
                ..
            }
        ) {
            return Err(error("Select an imported vector table"));
        }
        let previous = request
            .replace
            .map(|id| {
                self.project
                    .derived_results
                    .get(&id)
                    .cloned()
                    .ok_or_else(|| error("The result to refresh is unavailable"))
            })
            .transpose()?;
        let mut sources = vec![source.id];
        let sampling = sample
            .map(|r| -> Result<_, SessionError> {
                let raster = self.snapshot_raster_input(r.raster)?;
                let raster_parent = self
                    .project
                    .derived_results
                    .values()
                    .find(|d| d.outputs.iter().any(|o| o.layer_id == Some(r.raster.layer)))
                    .map(|d| d.id);
                sources.push(r.raster.layer);
                Ok(points::SamplingWork {
                    request: r,
                    raster,
                    raster_parent,
                })
            })
            .transpose()?;
        let destination = if let Some(old) = &previous {
            let id = old
                .outputs
                .first()
                .and_then(|o| o.layer_id)
                .ok_or_else(|| error("The result has no extract output"))?;
            if old
                .recipe
                .sources
                .first()
                .is_none_or(|s| s.layer_id != request.source)
                || old.outputs.len() != 1
                || id != LayerId(old.id)
            {
                return Err(error("A refresh must keep the original source identity"));
            }
            let key_column = match (&old.recipe.parameters, &sampling) {
                (DerivedOperation::ExtractByKeyV1 { key_column, .. }, None) => key_column,
                (DerivedOperation::SamplePointsV1 { record }, Some(work))
                    if old
                        .recipe
                        .sources
                        .get(1)
                        .is_some_and(|s| s.layer_id == work.request.raster.layer)
                        && record.terrain.as_ref().map(|t| t.source_id)
                            == work.request.raster.terrain_source =>
                {
                    &record.key_column
                }
                _ => {
                    return Err(error(
                        "A refresh must use the original operation, source layers and terrain tile",
                    ));
                }
            };
            if key_column != &request.key_column {
                return Err(error("A new source key needs a separate result"));
            }
            if id == source.id {
                return Err(error("A result cannot refresh from itself"));
            }
            sources.push(id);
            let layer = self
                .project
                .layer(id)
                .ok_or_else(|| error("The previous result layer was removed"))?;
            old.validate().map_err(error)?;
            old.outputs[0].validate_live_layer(layer).map_err(error)?;
            Some(layer.clone())
        } else {
            None
        };
        let parent_result = self
            .project
            .derived_results
            .values()
            .find(|r| r.outputs.iter().any(|o| o.layer_id == Some(source.id)))
            .map(|r| r.id);
        let control = TerrainReadControl::new(256 << 20)?;
        let lease = self.capture_result_lease(sources, control.clone())?;
        let db = self
            .db
            .as_ref()
            .ok_or(SessionError::NoDatabase)?
            .try_clone()?;
        let job = match self.register_analysis_job(
            &lease,
            source.id,
            request.operation_id,
            &sig,
            if sampling.is_some() {
                ["data.samples.preview", "data.samples.apply"]
            } else {
                ["data.result.preview", "data.result.apply"]
            },
            format!("Prepare {}", request.name),
            preview_only,
            inline,
        )? {
            JobTicket::Existing(r) => return Ok(BeginExtract::Existing(r)),
            JobTicket::New(j) => j,
        };
        Ok(BeginExtract::New(ExtractSnapshot {
            lease,
            job: Some(job),
            db: Some(db),
            request,
            signature: sig,
            sampling,
            source,
            previous,
            destination,
            measurement: self.measurement_policy().policy,
            parent_result,
        }))
    }
}
impl Drop for ExtractSnapshot {
    fn drop(&mut self) {
        if let Some(job) = self.job.take() {
            self.lease.gate.stop();
            self.lease.control().cancel();
            let _ = job.finish::<()>(Err(SessionError::Cancelled), Vec::new(), None);
        }
    }
}
impl ExtractSnapshot {
    pub fn job_id(&self) -> Option<&crate::JobId> {
        self.job.as_ref().map(JobHandle::id)
    }
    pub fn prepare(mut self) -> Result<PreparedResult, SessionError> {
        let Some(job) = self.job.take() else {
            return Err(error("Missing analysis job"));
        };
        let ctl = self.lease.capture.control.clone();
        let result = (|| {
            job.start_unless_cancelled(&|| ctl.check_cancelled().is_err())?;
            job.progress("Inspect source and stage features", 0, None);
            self.prepare_inner()
        })();
        match result {
            Ok(mut prepared) => {
                job.progress(
                    "Review result",
                    prepared.stage.output_rows,
                    Some(prepared.stage.output_rows),
                );
                prepared.snapshot.job = Some(job);
                Ok(prepared)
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
    fn prepare_inner(mut self) -> Result<PreparedResult, SessionError> {
        self.lease.capture.check()?;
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
        } = &self.source.kind
        else {
            return Err(error("Source is not a table"));
        };
        let operation = DerivedOperation::ExtractByKeyV1 {
            key_column: self.request.key_column.clone(),
            selection: self.request.selection.clone(),
        };
        let labels: BTreeSet<_> = self
            .destination
            .as_ref()
            .and_then(|l| l.kind.label_overrides())
            .into_iter()
            .flat_map(|m| m.keys().copied())
            .collect();
        let overrides: BTreeSet<_> = self
            .destination
            .as_ref()
            .into_iter()
            .flat_map(|l| l.feature_overrides.active().map(|(_, key, _)| key.clone()))
            .collect();
        let edges = self
            .previous
            .as_ref()
            .map(|r| result_table(r.run_id, "edges"));
        let run = self.request.operation_id;
        let db = self.db.take().ok_or(SessionError::NoDatabase)?;
        let spec = ExtractSpec {
            operation: &operation,
            table,
            geometry: geometry_column,
            crs: &crs.to_auth_string(),
            run_id: run,
            previous_edges: edges.as_deref(),
            label_ids: &labels,
            override_keys: &overrides,
            override_column: self
                .destination
                .as_ref()
                .and_then(|l| l.feature_overrides.key_column.as_deref()),
        };
        let (stage, sampling) = match &self.sampling {
            Some(work) => {
                let (stage, sampled) = work.prepare(db, spec, crs, self.lease.control())?;
                (stage, Some(sampled))
            }
            None => (prepare_extract(db, spec, self.lease.control())?, None),
        };
        let new_source = VectorSource::Table {
            table: result_table(run, "output"),
            geometry_column: geometry_column.clone(),
            crs: crs.clone(),
            derived: None,
        };
        let output = if let Some(existing) = &self.destination {
            let mut layer = existing.clone();
            let LayerKind::Vector { source, .. } = &mut layer.kind else {
                return Err(error("Previous result is not a vector layer"));
            };
            *source = new_source;
            layer
        } else {
            let mut layer = Layer::vector(&self.request.name, new_source, style.clone());
            layer.id = LayerId(run);
            layer
        };
        let mut warnings = Vec::new();
        if stage.output_rows == 0 {
            warnings.push("No features match this selection.".to_owned())
        }
        if stage.missing_selected > 0 {
            warnings.push(format!(
                "{} selected source keys are missing.",
                stage.missing_selected
            ))
        }
        let mut applied = self
            .previous
            .as_ref()
            .map(|r| r.applied_runs.clone())
            .unwrap_or_default();
        applied.insert(run, self.signature.clone());
        let mut descriptor = DerivedResult {
            id: self.request.replace.unwrap_or(run),
            run_id: run,
            applied_runs: applied,
            name: output.name.clone(),
            warnings,
            recipe: DerivedRecipe {
                version: 1,
                sources: vec![DerivedSource {
                    layer_id: self.source.id,
                    content_sha256: stage.input_hash.clone(),
                    crs: crs.to_auth_string(),
                    snapshot: DerivedStorage::Table {
                        table: result_table(run, "input"),
                    },
                    parent_result: self.parent_result,
                }],
                parameters: operation,
                measurement: self.measurement.clone(),
            },
            outputs: vec![DerivedOutput {
                role: "features".into(),
                layer_id: Some(output.id),
                storage: DerivedStorage::Table {
                    table: result_table(run, "output"),
                },
                schema: std::iter::once(DerivedField {
                    name: "rowid".into(),
                    data_type: "BIGINT".into(),
                })
                .chain(
                    stage
                        .estimate
                        .fields
                        .iter()
                        .chain(&stage.sample_fields)
                        .cloned(),
                )
                .collect(),
                content_sha256: stage.output_hash.clone(),
                records: stage.output_rows,
                lineage: DerivedLineage::FeatureEdges {
                    cardinality: LineageCardinality::OneToOne,
                    edges_table: result_table(run, "edges"),
                },
            }],
        };
        let sampled = sampling.map(|sample| {
            descriptor.warnings.extend(points::sample_warnings(
                Some(&sample.record.evidence),
                &sample.record.counts,
            ));
            descriptor.recipe.sources.push(sample.source);
            descriptor.recipe.parameters = DerivedOperation::SamplePointsV1 {
                record: Box::new(sample.record),
            };
            (sample.stamp, sample.assets)
        });
        descriptor.validate().map_err(error)?;
        let schema_changed = self
            .previous
            .as_ref()
            .is_some_and(|r| r.outputs[0].schema != descriptor.outputs[0].schema);
        let source_changed = self.previous.as_ref().is_some_and(|r| {
            r.recipe
                .sources
                .iter()
                .zip(&descriptor.recipe.sources)
                .any(|(a, b)| a.content_sha256 != b.content_sha256)
        });
        let requires_review = !stage.delta.affected_label_ids.is_empty()
            || !stage.delta.affected_override_keys.is_empty()
            || (schema_changed
                && self.destination.as_ref().is_some_and(|l| {
                    !l.feature_overrides.is_empty()
                        || l.kind.label_overrides().is_some_and(|o| !o.is_empty())
                }));
        let preview_digest = signature(&(
            &descriptor,
            &stage.delta,
            self.lease.revision,
            requires_review,
        ))?;
        let preview = ExtractPreview {
            result: descriptor,
            estimate: stage.estimate.clone(),
            delta: stage.delta.clone(),
            schema_changed,
            source_changed,
            requires_review,
            revision: self.lease.revision,
            preview_digest,
        };
        Ok(PreparedResult {
            snapshot: self,
            stage,
            sampled,
            preview,
            output,
        })
    }
}
impl Session {
    pub fn commit_extract_result(
        &mut self,
        prepared: PreparedResult,
        accepted_digest: &str,
    ) -> Result<ResultReceipt, SessionError> {
        let PreparedResult {
            mut snapshot,
            stage,
            sampled,
            preview,
            output,
        } = prepared;
        let job = snapshot
            .job
            .take()
            .ok_or_else(|| error("Missing prepared result job"))?;
        let prior_revision = self.revision();
        let receipt = ResultReceipt {
            result_id: preview.result.id,
            operation_id: preview.result.run_id,
        };
        let result=(||{
            if accepted_digest!=preview.preview_digest{return Err(error("The reviewed result does not match this preview"))}
            if preview.requires_review{return Err(error("This refresh affects manual labels or representation edits. Retain this result and create a separate one, or explicitly resolve those edits before refreshing."))}
            let (stamp,assets)=match sampled{Some((stamp,assets))=>(Some(stamp),assets),None=>(None,None)};
            self.publish_derived_result(&snapshot.lease,preview.result,vec![output],Box::new(stage),assets,||{if let Some(stamp)=stamp{stamp.check()?;}Ok(())})?;
            Ok(receipt)
        })().map_err(|e|if self.revision()==prior_revision && snapshot.lease.control().check_cancelled().is_err(){SessionError::Cancelled}else{e});
        let value = result.as_ref().ok().map(|r| serde_json::json!(r));
        job.finish(result, vec![], value)
    }
    pub fn inspect_results(&self) -> Vec<&DerivedResult> {
        self.project.derived_results.values().collect()
    }
}

#[cfg(test)]
mod tests;

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum ResultRunOutcome {
    Preview {
        preview: Box<ExtractPreview>,
    },
    Applied {
        receipt: ResultReceipt,
    },
    ExistingJob {
        id: String,
        state: crate::JobState,
        diagnostic: Option<String>,
    },
}
#[derive(JsonSchema)]
#[allow(dead_code)]
struct ResultSchemas {
    raster: crate::raster_analysis::RasterSchemas,
    request: ExtractResultRequest,
    sample_points: SamplePointsRequest,
    read_points: PointReadRequest,
    point_report: PointReadReport,
    summary: ResultSummary,
    status: ResultStatus,
    estimate: ExtractEstimate,
    run: ResultRunOutcome,
    result: DerivedResult,
}
pub(crate) fn schema_file_contents() -> String {
    let schema = schemars::generate::SchemaSettings::draft2020_12()
        .into_generator()
        .into_root_schema_for::<ResultSchemas>();
    let mut json = serde_json::to_string_pretty(&schema).expect("derived result schema serializes");
    json.push('\n');
    json
}
