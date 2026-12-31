//! Local geographic editing. A fork starts from one keyed, acquired table.
//! Preview and acceptance use the generation and history machinery of #432.
//! The comparison base is a retained immutable generation, never a second
//! mutable document. Incoming values are read from the current source layer.
use super::{check_cancel, extract_input, invalid, publication::Publish, source_crs};
use crate::{JobRequest, JobSpec, JobTicket, Session, SessionError};
use carto_core::{
    Layer, LayerId, LayerKind, LayerSource, Project, VectorSource,
    command::CommitControl,
    derived::{DerivedDescriptor, DerivedLineage, DerivedRecipe, GENERATION_PREFIX},
    editable::*,
};
use carto_data::{
    Database,
    derived_vector::{
        PreparedDerivedVector,
        extract::{
            ExtractInput,
            editable::{LocalContext, LocalGeneration, units},
        },
    },
};
use carto_terrain::TerrainReadControl;
use sha2::{Digest, Sha256};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use uuid::Uuid;

type Result<T> = std::result::Result<T, SessionError>;

fn decision(diff: &Difference) -> Result<String> {
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&(&diff.key, &diff.incoming))?)
    ))
}

pub struct EditCapture {
    project: Project,
    id: LayerId,
    db: Database,
    data_revision: u64,
    incarnation: String,
}

pub struct PreparedEdit {
    generation: PreparedDerivedVector<LocalGeneration>,
    preview: EditPreview,
    layer: Layer,
    incarnation: String,
    data_revision: u64,
    cancel: Arc<AtomicBool>,
}

impl PreparedEdit {
    pub fn preview(&self) -> &EditPreview {
        &self.preview
    }
}

fn saved(layer: &Layer) -> Result<&DerivedDescriptor> {
    let descriptor = layer
        .derived_result
        .as_deref()
        .filter(|d| matches!(d.recipe, DerivedRecipe::EditableV1 { .. }))
        .ok_or_else(|| invalid("Create an editable local copy before changing geographic data."))?;
    descriptor.validate_for(layer).map_err(invalid)?;
    Ok(descriptor)
}

// The keyed rows alone do not identify the source edition or its rights.
// Keep this binding immutable across local edits. Older forks remain editable,
// but their row-only snapshot cannot establish provenance for publication.
fn fork_origin(layer: &Layer, key: &str, input: &str, base: &str) -> Result<String> {
    let LayerKind::Vector { source, .. } = &layer.kind else {
        return Err(invalid("Choose an imported vector source."));
    };
    super::receipt::digest((
        "editable-origin-v1",
        layer.id,
        source,
        &layer.source,
        key,
        input,
        base,
    ))
}

// The review fingerprint covers the request before publication. This separate
// record can be checked on reopen, including the actual generation table and
// any refresh decisions. A table and its matching digest alone can be swapped
// between otherwise unrelated forks.
fn generation_id(layer: &Layer, descriptor: &DerivedDescriptor) -> Result<String> {
    let LayerKind::Vector { source, .. } = &layer.kind else {
        return Err(invalid("Choose an editable vector layer."));
    };
    super::receipt::digest((
        "editable-generation-v1",
        descriptor.result_id,
        source,
        &descriptor.source_snapshot,
        &descriptor.catalog_snapshot,
        &descriptor.recipe,
        &descriptor.content_snapshot,
    ))
}

/// Only one direct local polygon source can be cleared by author attestation.
/// A refresh decision can incorporate another edition whose rights were not
/// captured by this recipe. Neither that case nor catalog forks qualify.
pub(crate) fn verify_local_water(session: &Session, layer: &Layer) -> Result<()> {
    let descriptor = saved(layer)?;
    let DerivedRecipe::EditableV1 {
        source,
        source_key,
        base_table,
        base_digest,
        family,
        decisions,
    } = &descriptor.recipe
    else {
        return Err(invalid("Choose an editable polygon layer."));
    };
    let parent = session
        .project
        .layer(*source)
        .ok_or_else(|| invalid("Missing original."))?;
    if family != "polygon"
        || !decisions.is_empty()
        || descriptor.catalog_snapshot.is_some()
        || generation_id(layer, descriptor)? != descriptor.operation_id
        || parent.derived_result.is_some()
        || !matches!(parent.source, None | Some(LayerSource::LocalFileV1 { .. }))
        || source_crs(parent)? != descriptor.crs
    {
        return Err(invalid("Unverified local origin."));
    }

    let db = session.database().ok_or(SessionError::NoDatabase)?;
    let control = TerrainReadControl::new(MAX_BYTES as u64)?;
    let fingerprint = |input: &ExtractInput| -> Result<String> {
        if input.estimate(db)?.rows > MAX_FEATURES as u64 {
            return Err(invalid("Source exceeds editable row limit."));
        }
        let data = input.snapshot(db, &control)?;
        if data.bytes > MAX_BYTES as u64 {
            return Err(invalid("Source exceeds editable data limit."));
        }
        Ok(data.fingerprint)
    };
    let original = extract_input(parent, source_key)?;
    if carto_data::derived_vector::is_generation_table(&original.table)
        || fork_origin(parent, source_key, &fingerprint(&original)?, base_digest)?
            != descriptor.source_snapshot
    {
        return Err(invalid("The original does not match the saved fork."));
    }
    let mut local = extract_input(layer, FEATURE)?;
    let current = fingerprint(&local)?;
    if current != descriptor.content_snapshot {
        return Err(invalid("Modified editable generation."));
    }
    let base = if local.table == *base_table {
        current
    } else {
        local.table.clone_from(base_table);
        fingerprint(&local)?
    };
    if base != *base_digest {
        return Err(invalid("Modified comparison base."));
    }
    Ok(())
}

fn visible(project: &Project, id: LayerId) -> bool {
    let mut next = Some(id);
    while let Some(current) = next {
        if !project.layer(current).is_some_and(|layer| layer.visible) {
            return false;
        }
        next = project.locate(current).and_then(|(parent, _)| parent);
    }
    true
}

impl EditCapture {
    pub fn inspect(&self, cancel: Arc<AtomicBool>) -> Result<EditInspection> {
        check_cancel(&cancel)?;
        let layer = self
            .project
            .layer(self.id)
            .ok_or_else(|| invalid("Choose a local layer."))?;
        let descriptor = saved(layer)?;
        let DerivedRecipe::EditableV1 {
            source,
            source_key,
            base_table,
            base_digest,
            decisions,
            family,
        } = &descriptor.recipe
        else {
            return Err(invalid("Choose a local layer."));
        };
        let control = TerrainReadControl::with_cancellation(MAX_BYTES as u64, Arc::clone(&cancel))?;
        let input = extract_input(layer, FEATURE)?;
        let local = input.local_snapshot(&self.db, true, &control)?;
        let base = ExtractInput {
            table: base_table.clone(),
            ..input
        }
        .local_snapshot(&self.db, true, &control)?;
        if local.snapshot.fingerprint != descriptor.content_snapshot
            || base.snapshot.fingerprint != *base_digest
        {
            return Err(invalid(
                "The saved local data or comparison base has changed outside the editor.",
            ));
        }
        let incoming = || -> Result<Vec<Incoming>> {
            let original = self.project.layer(*source).ok_or_else(|| {
                invalid("The original layer was removed. The local copy is intact.")
            })?;
            if source_crs(original)? != descriptor.crs {
                return Err(invalid(
                    "The source CRS changed. Comparison requires matching coordinates.",
                ));
            }
            Ok(extract_input(original, source_key)?.local_incoming(
                &self.db,
                &descriptor.schema,
                &control,
            )?)
        };
        let (differences, incoming_error) = match incoming() {
            Ok(rows) => {
                let mut pending = vec![];
                for diff in compare_after_review(base.features, &local.features, rows, decisions) {
                    if decisions.get(&diff.key) != Some(&decision(&diff)?) {
                        pending.push(diff);
                    }
                }
                (pending, None)
            }
            Err(e) => (vec![], Some(e.to_string())),
        };
        check_cancel(&cancel)?;
        let (surface, canvas_error) = match Surface::for_features(&local.features) {
            Ok(value) => (Some(value), None),
            Err(error) => (None, Some(error)),
        };
        let (units, metres_per_unit) = units(&descriptor.crs);
        Ok(EditInspection {
            surface,
            canvas_error,
            units,
            metres_per_unit,
            revision: self.project.revision,
            layer_id: self.id,
            source: *source,
            crs: descriptor.crs.clone(),
            key_column: source_key.clone(),
            family: family.clone(),
            columns: descriptor.schema.clone(),
            base_snapshot: base_digest.clone(),
            render_ids: local
                .snapshot
                .features
                .into_iter()
                .map(|(k, v)| (k, v.id))
                .collect(),
            features: local.features,
            differences,
            incoming_error,
        })
    }

    pub fn prepare(self, request: EditRequest, cancel: Arc<AtomicBool>) -> Result<PreparedEdit> {
        self.prepare_with_nonce(request, LayerId::new(), cancel)
    }

    fn prepare_with_nonce(
        self,
        request: EditRequest,
        nonce: LayerId,
        cancel: Arc<AtomicBool>,
    ) -> Result<PreparedEdit> {
        check_cancel(&cancel)?;
        let resolution = if let Edit::Resolve { key, .. } = &request.edit {
            Some(
                self.inspect(Arc::clone(&cancel))?
                    .differences
                    .into_iter()
                    .find(|d| d.key == *key)
                    .ok_or_else(|| {
                        invalid("The source difference is no longer available. Inspect again.")
                    })?,
            )
        } else {
            None
        };
        let Self {
            mut project,
            id,
            db,
            data_revision,
            incarnation,
        } = self;
        if project.revision != request.expected_revision {
            return Err(SessionError::StaleRevision {
                expected: request.expected_revision,
                actual: project.revision,
            });
        }
        if project.lock_holder(id).is_some() || !visible(&project, id) {
            return Err(invalid("Use a visible, unlocked layer and parent groups."));
        }
        let old = project
            .layer(id)
            .ok_or_else(|| invalid("Choose a layer."))?;
        let (key, verified) = if let Edit::Fork { name, key_column } = &request.edit {
            if old.derived_result.is_some()
                || project.layer(nonce).is_some()
                || nonce.0.is_nil()
                || name.trim().is_empty()
                || name.len() > 256
                || name.chars().any(char::is_control)
            {
                return Err(invalid(
                    "Choose an imported source and a new name of 1 to 256 printable bytes.",
                ));
            }
            carto_core::feature_override::validate_key(key_column, false).map_err(invalid)?;
            (key_column.as_str(), true)
        } else {
            let prior = saved(old)?;
            (FEATURE, generation_id(old, prior)? == prior.operation_id)
        };
        let crs = source_crs(old)?;
        let seed = format!("{}:{id}:{}:{nonce}", project.document_id, project.revision);
        let control = TerrainReadControl::with_cancellation(MAX_BYTES as u64, Arc::clone(&cancel))?;
        let table = format!("{GENERATION_PREFIX}{}", Uuid::new_v4().simple());
        let generation = extract_input(old, key)?.prepare_local(
            db,
            table.clone(),
            &request.edit,
            LocalContext {
                seed: &seed,
                metres_per_unit: units(&crs).1,
                resolution: resolution.as_ref(),
            },
            &control,
        )?;
        check_cancel(&cancel)?;
        let data = generation.descriptor();
        let mut warnings=vec!["Coordinates are source XY. Local changes never write to the acquired layer or its provider.".into()];
        let fingerprint = format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(&(
                "local-edit-v1",
                &project,
                &request,
                nonce,
                id,
                &data.input_digest,
                &resolution,
                &data.output.fingerprint
            ))?)
        );
        let (mut result, mut recipe, source_snapshot, catalog_snapshot) = if let Edit::Fork {
            name,
            key_column,
        } = &request.edit
        {
            let LayerKind::Vector { source, style, .. } = &old.kind else {
                return Err(invalid("Choose an imported vector source."));
            };
            let mut fork = Layer::vector(name, source.clone(), style.clone());
            fork.id = nonce;
            let recipe = DerivedRecipe::EditableV1 {
                source: id,
                source_key: key_column.clone(),
                base_table: table.clone(),
                base_digest: data.output.fingerprint.clone(),
                family: data.family.clone(),
                decisions: Default::default(),
            };
            let catalog = match &old.source {
                Some(LayerSource::Catalog { snapshot }) => Some(snapshot.clone()),
                _ => None,
            };
            warnings.push("The original keeps its label overrides and paper-space adjustments. Use bc_feature_id to target the copy.".into());
            let origin = fork_origin(
                old,
                key_column,
                &data.input_digest,
                &data.output.fingerprint,
            )?;
            (fork, recipe, origin, catalog)
        } else {
            let prior = saved(old)?;
            if data.input_digest != prior.content_snapshot
                || prior.schema != data.output.columns
                || !matches!(&prior.recipe,DerivedRecipe::EditableV1{family,..} if family==&data.family)
            {
                return Err(invalid(
                    "The local source changed or its geometry family is incompatible.",
                ));
            }
            let affected = |key: &str| data.before.iter().any(|f| f.id == key);
            if old
                .feature_overrides
                .active()
                .any(|(_, key, _)| affected(key))
                || old.kind.label_overrides().is_some_and(|labels| {
                    data.affected_rows
                        .iter()
                        .any(|row| labels.contains_key(row))
                })
            {
                return Err(invalid(
                    "Review manual labels and representation overrides on these features first. Nothing was changed.",
                ));
            }
            match &request.edit {
                Edit::Adjust{change} if change.neighbor.is_some()=>warnings.push("Both polygons move together. The complete coverage was checked for overlaps, matching edges and unchanged union.".into()),
                Edit::Resolve{choice:Resolution::KeepLocal,..}=>warnings.push("Keeps the local data and acknowledges just this incoming value. Future changes will be shown again.".into()),
                _=>warnings.push("Topology is checked per feature. This edit is independent of neighboring boundaries.".into())
            }
            (
                old.clone(),
                prior.recipe.clone(),
                prior.source_snapshot.clone(),
                prior.catalog_snapshot.clone(),
            )
        };
        let LayerKind::Vector {
            source: VectorSource::Table {
                table: destination, ..
            },
            ..
        } = &mut result.kind
        else {
            return Err(invalid("Choose a vector table."));
        };
        if let Some(diff) = &resolution
            && let DerivedRecipe::EditableV1 { decisions, .. } = &mut recipe
        {
            decisions.insert(diff.key.clone(), decision(diff)?);
        }
        *destination = table;
        let rows = data.output.features.len();
        let mut descriptor = DerivedDescriptor {
            version: 1,
            result_id: result.id,
            recipe,
            lineage: DerivedLineage::Editable,
            source_snapshot,
            catalog_snapshot,
            crs: crs.clone(),
            measurement_policy: project.measurement_policy.clone(),
            schema: data.output.columns.clone(),
            rows: rows as u64,
            content_snapshot: data.output.fingerprint.clone(),
            operation_id: fingerprint.clone(),
            warnings: warnings.clone(),
        };
        // Legacy and mismatched generations stay editable, but editing them
        // must never establish a new chain of provenance.
        if verified {
            descriptor.operation_id = generation_id(&result, &descriptor)?;
        }
        result.derived_result = Some(Box::new(descriptor));
        if let Some(current) = project.layer_mut(result.id) {
            *current = result.clone();
        } else {
            project
                .attach(None, usize::MAX, result.clone())
                .map_err(|_| invalid("Could not add the local copy."))?;
        }
        project.validate_terrain_storage().map_err(invalid)?;
        let preview = EditPreview {
            review: EditReview {
                document_id: project.document_id,
                layer_id: id,
                request,
                nonce,
                fingerprint,
            },
            result_layer_id: result.id,
            crs,
            adjustment: data.adjustment.clone(),
            resolution,
            before: data.before.clone(),
            after: data.after.clone(),
            rows,
            warnings,
        };
        check_cancel(&cancel)?;
        Ok(PreparedEdit {
            generation,
            preview,
            layer: result,
            incarnation,
            data_revision,
            cancel,
        })
    }
}

impl Session {
    pub fn capture_editable(&self, id: &str) -> Result<EditCapture> {
        Ok(EditCapture {
            project: self.project.clone(),
            id: self.existing_layer(id)?,
            db: self
                .database()
                .ok_or(SessionError::NoDatabase)?
                .try_clone()?,
            data_revision: self.data_revision,
            incarnation: self.agent_document_control().incarnation_id().to_string(),
        })
    }
    pub fn editable_get(&self, id: &str, cancel: Arc<AtomicBool>) -> Result<EditInspection> {
        self.capture_editable(id)?.inspect(cancel)
    }
    pub fn editable_preview(
        &self,
        id: &str,
        request: EditRequest,
        cancel: Arc<AtomicBool>,
    ) -> Result<EditPreview> {
        Ok(self.capture_editable(id)?.prepare(request, cancel)?.preview)
    }
    pub fn editable_apply(
        &mut self,
        id: &str,
        review: EditReview,
        cancel: Arc<AtomicBool>,
    ) -> Result<EditResult> {
        self.check_revision(Some(review.request.expected_revision))?;
        if self.document_id() != review.document_id || Self::parse_id(id)? != review.layer_id {
            return Err(invalid("The review belongs to another document or layer."));
        }
        let prepared = self.capture_editable(id)?.prepare_with_nonce(
            review.request.clone(),
            review.nonce,
            cancel,
        )?;
        if prepared.preview.review != review {
            return Err(invalid("The reviewed features changed. Preview again."));
        }
        self.insert_editable(prepared)
    }
    pub fn insert_editable(&mut self, prepared: PreparedEdit) -> Result<EditResult> {
        let PreparedEdit {
            generation,
            preview,
            layer,
            incarnation,
            data_revision,
            cancel,
        } = prepared;
        let review = preview.review;
        check_cancel(&cancel)?;
        self.check_revision(Some(review.request.expected_revision))?;
        self.check_unlocked(review.layer_id)?;
        if self.document_id() != review.document_id
            || self.agent_document_control().incarnation_id().to_string() != incarnation
            || self.data_revision != data_revision
            || self.database().map(Database::id) != Some(generation.database_id())
            || self.history.is_open()
        {
            return Err(invalid(
                "The document changed. Review this geographic edit again.",
            ));
        }
        let before = self.project.layer(layer.id).cloned();
        let id = layer.id;
        let control = CommitControl::default();
        let stop = control.clone();
        let token = Arc::clone(&cancel);
        let spec = JobSpec::import("data.editable.apply", JobRequest::default())
            .labelled("Publish geographic edit")
            .for_layer(id)
            .run_inline()
            .on_cancel(move || {
                stop.stop();
                token.store(true, Ordering::Release);
            });
        let JobTicket::New(job) = self.register_job_with_read_cancellation(spec, &cancel)? else {
            return Err(invalid("Could not register the geographic edit."));
        };
        let result = (|| {
            job.start_unless_cancelled(&|| cancel.load(Ordering::Acquire))?;
            check_cancel(&cancel)?;
            self.publish_vector_revision(
                generation,
                Publish {
                    before,
                    after: layer,
                },
                review.fingerprint,
                &control,
                &cancel,
            )?;
            Ok(EditResult {
                layer_id: id,
                revision: self.revision(),
                feature_ids: preview.after.into_iter().map(|f| f.id).collect(),
            })
        })();
        let value = result
            .as_ref()
            .ok()
            .map(|_| serde_json::json!({"layer_id":id}));
        job.finish(result, vec![], value)
    }
}
