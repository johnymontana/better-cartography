//! Previewed classification on an immutable read snapshot. The native
//! inspector retains a prepared edit. CLI and local tools replay the exact
//! recipe and compare the review before acquiring command admission.
use crate::{
    Session, SessionError, ValidationProblem, constraint_edits::EditIntent, package_io, style_patch,
};
use carto_core::{
    ArtKind, LayerId, LayerKind, Project, VectorSource,
    command::{Command, SetStyle},
    measurement::MeasurementPolicy,
    thematic::{self, Binding, BreakPolicy, Inspection, Preview, Review, ThematicSpec},
};
use carto_data::{DatabaseReadCapture, thematic as data};
use carto_terrain::TerrainReadControl;
use sha2::{Digest, Sha256};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

fn invalid(reason: impl ToString) -> SessionError {
    SessionError::Validation(vec![ValidationProblem {
        path: "/thematic".into(),
        code: "classification".into(),
        message: reason.to_string(),
    }])
}

struct Source {
    incarnation: String,
    data_revision: u64,
    database_id: u64,
}
pub struct ThematicCapture {
    source: Source,
    project: Project,
    database: DatabaseReadCapture,
    id: LayerId,
    spec: ThematicSpec,
    policy: MeasurementPolicy,
}

pub struct PreparedThematic {
    source: Source,
    preview: Preview,
    command: SetStyle,
    cancel: Arc<AtomicBool>,
}

impl PreparedThematic {
    pub fn preview(&self) -> &Preview {
        &self.preview
    }
}

impl Session {
    pub fn thematic_inspect(&self, id: &str) -> Result<Inspection, SessionError> {
        self.vector_style(id)?;
        let layer = self
            .project
            .layer(Self::parse_id(id)?)
            .ok_or_else(|| SessionError::LayerNotFound(id.into()))?;
        Ok(Inspection {
            revision: self.revision(),
            binding: layer.thematic.clone(),
        })
    }

    pub fn thematic_sizes(
        &self,
        id: &str,
        probe: thematic::magnitude::SizeProbe,
    ) -> Result<thematic::magnitude::EffectiveSizes, SessionError> {
        let binding = self
            .thematic_inspect(id)?
            .binding
            .ok_or_else(|| invalid("Choose a layer with a saved magnitude mapping."))?;
        binding.inspect_sizes(probe).map_err(invalid)
    }

    pub fn capture_thematic(
        &self,
        id: &str,
        spec: ThematicSpec,
    ) -> Result<ThematicCapture, SessionError> {
        spec.validate().map_err(invalid)?;
        self.vector_style(id)?;
        let database = self
            .database()
            .ok_or(SessionError::NoDatabase)?
            .capture_read_snapshot()?;
        Ok(ThematicCapture {
            source: Source {
                incarnation: self.agent_document_control().incarnation_id().to_string(),
                data_revision: self.data_revision,
                database_id: database.id(),
            },
            project: self.project.clone(),
            database,
            id: Self::parse_id(id)?,
            spec,
            policy: self.measurement_policy().policy,
        })
    }

    fn stage_thematic(
        &self,
        id: &str,
        spec: ThematicSpec,
    ) -> Result<PreparedThematic, SessionError> {
        let token = Arc::default();
        let _lease = self
            .active_agent_run()
            .map(|agent| agent.track_read_cancellation(&token))
            .transpose()?;
        self.capture_thematic(id, spec)?.prepare(token)
    }

    pub fn thematic_preview(&self, id: &str, spec: ThematicSpec) -> Result<Preview, SessionError> {
        Ok(self.stage_thematic(id, spec)?.preview)
    }

    pub fn thematic_apply(&mut self, id: &str, review: Review) -> Result<bool, SessionError> {
        self.check_revision(Some(review.revision))?;
        if self.document_id() != review.document_id || Self::parse_id(id)? != review.layer_id {
            return Err(invalid(
                "This preview belongs to a different document or layer.",
            ));
        }
        let prepared = self.stage_thematic(id, review.spec.clone())?;
        if prepared.preview.review != review {
            return Err(invalid(
                "Classification changed. Preview the current data again.",
            ));
        }
        self.publish_thematic(prepared, EditIntent::Capability)
    }

    pub fn insert_thematic(&mut self, prepared: PreparedThematic) -> Result<bool, SessionError> {
        self.publish_thematic(prepared, EditIntent::Manual)
    }

    fn publish_thematic(
        &mut self,
        prepared: PreparedThematic,
        intent: EditIntent,
    ) -> Result<bool, SessionError> {
        let PreparedThematic {
            source,
            preview,
            command,
            cancel,
        } = prepared;
        let review = preview.review;
        self.terrain_writable()?;
        self.check_page_snapshot(&source.incarnation, review.revision)?;
        if self.document_id() != review.document_id
            || self.data_revision != source.data_revision
            || self.database().map(|db| db.id()) != Some(source.database_id)
        {
            return Err(invalid("Data changed. Preview the current data again."));
        }
        self.check_unlocked(review.layer_id)?;
        self.check_style_constraints(&review.layer_id.to_string(), intent)?;
        if cancel.load(Ordering::Acquire) {
            return Err(SessionError::Cancelled);
        }
        self.execute_command(Some(Box::new(command)))
    }

    pub fn thematic_detach(
        &mut self,
        id: &str,
        expected_revision: u64,
    ) -> Result<bool, SessionError> {
        self.terrain_writable()?;
        self.check_revision(Some(expected_revision))?;
        let layer = self.existing_layer(id)?;
        self.check_unlocked(layer)?;
        self.check_style_constraints(id, EditIntent::Capability)?;
        if self.thematic_inspect(id)?.binding.is_none() {
            return Ok(false);
        }
        let command = SetStyle::for_classification(layer, self.style(id)?, None);
        self.execute_command(Some(Box::new(command)))
    }
}

impl ThematicCapture {
    pub fn prepare(self, cancel: Arc<AtomicBool>) -> Result<PreparedThematic, SessionError> {
        if cancel.load(Ordering::Acquire) {
            return Err(SessionError::Cancelled);
        }
        let prepared = self.prepare_inner(cancel.clone());
        if cancel.load(Ordering::Acquire) {
            return Err(SessionError::Cancelled);
        }
        prepared
    }

    fn prepare_inner(self, cancel: Arc<AtomicBool>) -> Result<PreparedThematic, SessionError> {
        let layer = self
            .project
            .layer(self.id)
            .ok_or_else(|| SessionError::LayerNotFound(self.id.to_string()))?;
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
        } = &layer.kind
        else {
            return Err(invalid("Select an imported vector table."));
        };
        let previous = layer.thematic.as_deref();
        let template = if let Some(binding) = previous {
            if data::generated_style(binding, style).map_err(invalid)? != *style {
                return Err(invalid(
                    "The generated rules were edited. Detach the classification to keep these rules.",
                ));
            }
            binding.template.clone()
        } else if let [rule] = style.rules.as_slice()
            && rule.filter.is_none()
        {
            rule.clone()
        } else {
            return Err(invalid(
                "Choose a single unfiltered symbol before classifying. Existing rules will not be replaced.",
            ));
        };
        // Reject expansion before cloning a complex symbol for each rule.
        if serde_json::to_vec(&template)?.len() > (16 << 20) / (usize::from(self.spec.classes) + 3)
        {
            return Err(invalid(
                "The template symbol is too large for this many classes.",
            ));
        }
        let density = if self.spec.per_square_km {
            Some(data::density(
                self.policy,
                crs.to_auth_string(),
                geometry_column.clone(),
            )?)
        } else {
            None
        };
        let control =
            TerrainReadControl::with_cancellation(64 << 20, cancel.clone()).map_err(invalid)?;
        let snapshot = self
            .database
            .prepare_cancellable(&control, "classification")?;
        let rows = data::read(&snapshot, table, &self.spec, density.as_ref(), &cancel)?;
        snapshot.validate()?;
        drop(snapshot);
        let (classes, summary) = thematic::estimate(&self.spec, &rows, &cancel).map_err(invalid)?;
        let mut binding = Binding {
            sizes: None,
            algorithm_version: thematic::VERSION,
            break_policy: BreakPolicy::Fixed,
            input_revision: self.project.revision,
            spec: self.spec,
            density,
            classes,
            summary,
            template,
        };
        binding.sizes = binding.size_report(&rows).map_err(invalid)?;
        let new_style = data::generated_style(&binding, style).map_err(invalid)?;
        style_patch::validate_style_semantics(&new_style).map_err(SessionError::Validation)?;
        let membership_changes = previous
            .filter(|prior| {
                prior.spec.value_sql == binding.spec.value_sql
                    && prior.spec.denominator_sql == binding.spec.denominator_sql
                    && prior.density == binding.density
            })
            .map(|prior| {
                rows.iter()
                    .filter(|row| prior.class_id(row) != binding.class_id(row))
                    .count()
            });
        // Every legend can be affected by a changed rule list, including
        // those without any manual entry overrides yet.
        let affected_legends: Vec<_> = self
            .project
            .pages
            .iter()
            .flat_map(|page| carto_core::art::group::all_nodes(&page.items))
            .filter(|node| matches!(node.kind, ArtKind::Legend { .. }))
            .map(|node| node.id)
            .collect();
        let digest = Sha256::digest(serde_json::to_vec(&(
            &binding,
            &affected_legends,
            membership_changes,
        ))?);
        let preview = Preview {
            sizes: binding.sizes.clone(),
            review: Review {
                document_id: self.project.document_id,
                layer_id: self.id,
                revision: self.project.revision,
                spec: binding.spec.clone(),
                fingerprint: format!("{digest:x}"),
            },
            summary: binding.summary.clone(),
            classes: binding.classes.clone(),
            previous: previous.map(|b| b.summary.clone()),
            membership_changes,
            affected_legends,
        };
        let mut candidate = self.project;
        let mut check = SetStyle::for_classification(
            self.id,
            new_style.clone(),
            Some(Box::new(binding.clone())),
        );
        check.apply(&mut candidate)?;
        candidate.refresh_schema_version();
        if !package_io::fits_after_import(candidate)? {
            return Err(invalid(
                "The resulting style exceeds the package's project metadata limit.",
            ));
        }
        Ok(PreparedThematic {
            source: self.source,
            preview,
            command: SetStyle::for_classification(self.id, new_style, Some(Box::new(binding))),
            cancel,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capabilities::conformance::invoke_approved;
    use crate::invoke::{InvokeRequest, Outcome};
    use serde_json::{Value, json};

    fn invoke(session: &mut Session, name: &str, args: Value) -> Value {
        let outcome = invoke_approved(session, InvokeRequest::new(name, args));
        let Outcome::Success { result, .. } = outcome else {
            panic!("{name}: {}", outcome.to_json())
        };
        result
    }

    #[test]
    fn thematic_adapters_replay_review_and_preserve_fixed_rules() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("thematic.geojson");
        let features:Vec<_>=[-5,0,0,0,4,5,100].into_iter().map(|n|json!({
            "type":"Feature","properties":{"n":n},"geometry":{"type":"Point","coordinates":[1,2]}
        })).collect();
        std::fs::write(
            &path,
            json!({"type":"FeatureCollection","features":features}).to_string(),
        )
        .unwrap();
        let mut s = Session::new("Thematic");
        let id = s.import_vector(&path, None).unwrap().id;
        let spec: ThematicSpec = serde_json::from_value(json!({
            "value_sql":"n * 2","method":"quantile","classes":3,"units":"people",
            "low":"#abc","high":"#456","null_color":"#999","invalid_color":"#ccc"
        }))
        .unwrap();
        let before = s.project_json().unwrap();
        let original = s.style(&id).unwrap();
        let p = s.thematic_preview(&id, spec.clone()).unwrap();
        assert_eq!(p.summary.counts, [4, 1, 2]);
        let report = invoke(
            &mut s,
            "style.thematic.preview",
            json!({"layer_id":id,"spec":spec}),
        );
        assert_eq!(report, serde_json::to_value(&p).unwrap());
        let native = s
            .capture_thematic(&id, spec.clone())
            .unwrap()
            .prepare(Arc::default())
            .unwrap();
        assert_eq!(native.preview(), &p);
        let mut forged = p.review.clone();
        forged.spec.reverse = true;
        assert!(s.thematic_apply(&id, forged).is_err());
        assert!(
            s.capture_thematic(&id, spec.clone())
                .unwrap()
                .prepare(Arc::new(AtomicBool::new(true)))
                .is_err()
        );
        assert_eq!(s.project_json().unwrap(), before);
        assert_eq!(
            invoke(
                &mut s,
                "style.thematic.apply",
                json!({"layer_id":id,"review":report["review"]})
            ),
            true
        );
        assert!(s.insert_thematic(native).is_err());
        let binding = s.thematic_inspect(&id).unwrap().binding.unwrap();
        assert_eq!(binding.classes, p.classes);
        assert_eq!(binding.summary, p.summary);
        let inspected = invoke(&mut s, "style.thematic.get", json!({"layer_id":id}));
        assert_eq!(
            inspected["binding"],
            serde_json::to_value(&binding).unwrap()
        );
        let fixed = s.style(&id).unwrap();
        assert_eq!(fixed.rules.len(), 5);
        assert!(s.set_style(&id, original.clone()).is_err());
        s.undo().unwrap();
        assert!(s.thematic_inspect(&id).unwrap().binding.is_none());
        assert_eq!(s.style(&id).unwrap(), original);
        s.redo().unwrap();
        assert_eq!(s.style(&id).unwrap(), fixed);
        assert_eq!(s.project.schema_version, 23);

        let package = dir.path().join("Thematic.bcarto");
        s.save_package(&package).unwrap();
        let mut reopened = Session::open_package(&package).unwrap();
        assert_eq!(
            reopened.thematic_inspect(&id).unwrap().binding.as_ref(),
            Some(&binding)
        );
        reopened.set_column(&id, "n", "n + 100").unwrap();
        assert_eq!(reopened.style(&id).unwrap(), fixed);
        assert_eq!(
            reopened.thematic_inspect(&id).unwrap().binding.as_ref(),
            Some(&binding)
        );
        let current = reopened.thematic_preview(&id, spec.clone()).unwrap();
        assert_eq!(current.membership_changes, Some(5));
        assert_eq!(current.previous.unwrap().minimum, Some(-10.));
        assert_eq!(current.summary.minimum, Some(190.));
        let next = reopened
            .capture_thematic(&id, spec.clone())
            .unwrap()
            .prepare(Arc::default())
            .unwrap();
        reopened.insert_thematic(next).unwrap();
        assert_ne!(reopened.style(&id).unwrap(), fixed);
        reopened.undo().unwrap();
        assert_eq!(reopened.style(&id).unwrap(), fixed);
        reopened.set_layer_locked(&id, true).unwrap();
        assert!(reopened.thematic_apply(&id, current.review).is_err());
        let current = reopened.thematic_preview(&id, spec).unwrap();
        assert!(reopened.thematic_apply(&id, current.review).is_err());
        assert!(reopened.thematic_detach(&id, reopened.revision()).is_err());
        reopened.set_layer_locked(&id, false).unwrap();
        let rev = reopened.revision();
        assert_eq!(
            invoke(
                &mut reopened,
                "style.thematic.remove_binding",
                json!({"layer_id":id,"expected_revision":rev})
            ),
            true
        );
        assert!(reopened.thematic_inspect(&id).unwrap().binding.is_none());
        assert_eq!(reopened.style(&id).unwrap(), fixed);
        reopened.undo().unwrap();
        assert_eq!(
            reopened.thematic_inspect(&id).unwrap().binding.as_ref(),
            Some(&binding)
        );
        reopened.redo().unwrap();
        reopened.set_style(&id, original).unwrap();
    }
}
