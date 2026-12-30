//! Reviewed scale variants replace only the rendering companion. The
//! authoritative source, feature identities and overrides stay in place.
use super::{check_cancel, extract_input, invalid, publication::Publish, source_crs, source_layer};
use crate::{JobRequest, JobSpec, JobTicket, Session, SessionError};
use carto_core::{
    Layer, LayerId, LayerKind, Project, command::CommitControl, coverage::*,
    derived::GENERATION_PREFIX,
};
use carto_data::{
    Database,
    derived_vector::{
        PreparedDerivedVector,
        extract::{coverage::CoverageGeneration, editable::units},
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
pub struct CoverageCapture {
    project: Project,
    id: LayerId,
    db: Database,
    data_revision: u64,
    incarnation: String,
}

pub struct PreparedCoverage {
    generation: PreparedDerivedVector<CoverageGeneration>,
    preview: CoveragePreview,
    layer: Layer,
    incarnation: String,
    data_revision: u64,
    cancel: Arc<AtomicBool>,
}

impl PreparedCoverage {
    pub fn preview(&self) -> &CoveragePreview {
        &self.preview
    }
}

impl CoverageCapture {
    pub fn inspect(&self, cancel: Arc<AtomicBool>) -> Result<CoverageInspection> {
        let layer = source_layer(&self.project, self.id)?;
        let crs = source_crs(layer)?;
        let LayerKind::Vector { style, .. } = &layer.kind else {
            return Err(invalid("Choose an imported polygon layer."));
        };
        let mut stale = vec![];
        for v in &layer.coverage {
            check_cancel(&cancel)?;
            let input = extract_input(layer, &v.settings.key_column)?;
            if !self
                .db
                .coverage_current(&input.table, &input.geometry, &crs, v)
                .unwrap_or(false)
            {
                stale.push(v.settings.name.clone());
            }
        }
        check_cancel(&cancel)?;
        Ok(CoverageInspection {
            layer_id: self.id,
            revision: self.project.revision,
            metres_per_unit: units(&crs).1,
            crs,
            generalize: style.generalize,
            variants: layer.coverage.clone(),
            stale,
        })
    }

    pub fn prepare(
        self,
        request: CoverageRequest,
        cancel: Arc<AtomicBool>,
    ) -> Result<PreparedCoverage> {
        check_cancel(&cancel)?;
        let Self {
            mut project,
            id,
            db,
            data_revision,
            incarnation,
        } = self;
        if request.expected_revision != project.revision {
            return Err(SessionError::StaleRevision {
                expected: request.expected_revision,
                actual: project.revision,
            });
        }
        if project.lock_holder(id).is_some() {
            return Err(invalid(
                "Unlock the layer and its parent groups before changing scale representations.",
            ));
        }
        request.settings.validate().map_err(invalid)?;
        let old = source_layer(&project, id)?;
        let crs = source_crs(old)?;
        let input = extract_input(old, &request.settings.key_column)?;
        let mut warnings=vec!["Only shared interior edges are simplified. Source coordinates remain authoritative for geographic export.".into()];
        if matches!(&old.kind,LayerKind::Vector{style,..} if !style.generalize) {
            warnings.push("This layer has opted out of generalization. Enable generalization in its style to display scale representations.".into());
        }
        if let Some(prior) = old
            .coverage
            .iter()
            .find(|v| v.settings.name == request.settings.name)
        {
            warnings
                .push("Replaces the saved representation with this name in one undo step.".into());
            if !prior.drawings.is_empty() {
                warnings.push(format!("Replacing this generation will remove {} hand-edited scale drawings. Choose a new name to retain them, or undo the replacement to recover them.",prior.drawings.len()));
            }
            if !db
                .coverage_current(&input.table, &input.geometry, &crs, prior)
                .unwrap_or(false)
            {
                if old.feature_overrides.active().next().is_some()
                    || old.kind.label_overrides().is_some_and(|o| !o.is_empty())
                {
                    return Err(invalid(
                        "Changed source identities or geometry. Review manual labels and representation overrides before replacing this variant.",
                    ));
                }
                warnings.push("The previous source changed. Review the newly keyed coverage before replacing its representation.".into());
            }
        }
        if !request.settings.enabled {
            warnings
                .push("This variant is disabled. Its range will not select this geometry.".into());
        }
        let control = TerrainReadControl::with_cancellation(
            carto_core::editable::MAX_BYTES as u64,
            Arc::clone(&cancel),
        )?;
        let table = format!("{GENERATION_PREFIX}{}", Uuid::new_v4().simple());
        let generation =
            input.prepare_coverage(db, table, crs.clone(), request.settings.clone(), &control)?;
        check_cancel(&cancel)?;
        let data = generation.descriptor();
        let variant = &data.variant;
        let mut layer = old.clone();
        layer
            .coverage
            .retain(|v| v.settings.name != request.settings.name);
        layer.coverage.push(variant.clone());
        layer
            .coverage
            .sort_by(|a, b| a.settings.name.cmp(&b.settings.name));
        validate_layer(&layer).map_err(invalid)?;
        let fingerprint = format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(&(
                "coverage-v1",
                &project,
                id,
                &request,
                &variant.source_snapshot,
                &variant.output_snapshot
            ))?)
        );
        *project
            .layer_mut(id)
            .ok_or_else(|| invalid("Choose an existing source."))? = layer.clone();
        // A detached preview bypasses the history rescan for tree changes.
        project.refresh_schema_version();
        project.validate_terrain_storage().map_err(invalid)?;
        let preview = CoveragePreview {
            ground_metres: request.settings.ground_metres(),
            review: CoverageReview {
                request,
                layer_id: id,
                document_id: project.document_id,
                fingerprint,
            },
            counts: variant.counts.clone(),
            crs,
            before: data.before.clone(),
            after: data.after.clone(),
            warnings,
        };
        Ok(PreparedCoverage {
            generation,
            preview,
            layer,
            incarnation,
            data_revision,
            cancel,
        })
    }
}

impl Session {
    pub fn capture_coverage(&self, id: &str) -> Result<CoverageCapture> {
        Ok(CoverageCapture {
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
    pub fn coverage_get(&self, id: &str, cancel: Arc<AtomicBool>) -> Result<CoverageInspection> {
        self.capture_coverage(id)?.inspect(cancel)
    }
    pub fn coverage_preview(
        &self,
        id: &str,
        request: CoverageRequest,
        cancel: Arc<AtomicBool>,
    ) -> Result<CoveragePreview> {
        Ok(self.capture_coverage(id)?.prepare(request, cancel)?.preview)
    }
    pub fn coverage_apply(
        &mut self,
        id: &str,
        review: CoverageReview,
        cancel: Arc<AtomicBool>,
    ) -> Result<CoverageResult> {
        self.check_revision(Some(review.request.expected_revision))?;
        if self.document_id() != review.document_id || Self::parse_id(id)? != review.layer_id {
            return Err(invalid("The review belongs to another document or layer."));
        }
        let prepared = self
            .capture_coverage(id)?
            .prepare(review.request.clone(), cancel)?;
        if prepared.preview.review != review {
            return Err(invalid(
                "The reviewed source features changed. Preview again.",
            ));
        }
        self.insert_coverage(prepared)
    }
    pub fn insert_coverage(&mut self, prepared: PreparedCoverage) -> Result<CoverageResult> {
        let PreparedCoverage {
            generation,
            preview,
            layer,
            incarnation,
            data_revision,
            cancel,
        } = prepared;
        let review = preview.review;
        let name = review.request.settings.name.clone();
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
                "The document changed. Review this scale representation again.",
            ));
        }
        let before = self.project.layer(layer.id).cloned();
        let id = layer.id;
        let control = CommitControl::default();
        let stop = control.clone();
        let token = Arc::clone(&cancel);
        let spec = JobSpec::import("data.coverage.apply", JobRequest::default())
            .labelled("Publish scale representation")
            .for_layer(id)
            .run_inline()
            .on_cancel(move || {
                stop.stop();
                token.store(true, Ordering::Release);
            });
        let JobTicket::New(job) = self.register_job_with_read_cancellation(spec, &cancel)? else {
            return Err(invalid("Could not register the scale representation."));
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
            Ok(CoverageResult {
                layer_id: id,
                revision: self.revision(),
                name,
            })
        })();
        let value = result
            .as_ref()
            .ok()
            .map(|_| serde_json::json!({"layer_id":id}));
        job.finish(result, vec![], value)
    }
}
