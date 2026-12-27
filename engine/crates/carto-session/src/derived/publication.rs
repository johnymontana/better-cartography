//! SQL commit precedes final history admission. Until publication is accepted,
//! the owner can still remove the table on cancellation or failed compensation.
use carto_core::command::{ChangeFacet, ChangeSet, Command, CommandError};

use super::*;
use crate::derived_terrain::{PreparedGenerationPublication, referenced_generation_tables};

#[derive(Debug)]
pub(super) struct Publish {
    pub(super) before: Option<Layer>,
    pub(super) after: Layer,
}

impl Publish {
    fn title(&self) -> &'static str {
        if self
            .before
            .as_ref()
            .is_some_and(|old| old.coverage != self.after.coverage)
        {
            return "Set polygon scale representation";
        }
        if self
            .after
            .derived_result
            .as_ref()
            .is_some_and(|d| d.recipe.sample().is_some())
        {
            return "Sample raster at points";
        }
        if self
            .after
            .derived_result
            .as_ref()
            .is_some_and(|d| matches!(d.recipe, DerivedRecipe::EditableV1 { .. }))
        {
            return if self.before.is_some() {
                "Edit local features"
            } else {
                "Create editable local copy"
            };
        }
        if self
            .after
            .derived_result
            .as_ref()
            .is_some_and(|d| d.recipe.process().is_some())
        {
            return "Prepare vector layer";
        }
        if self
            .after
            .derived_result
            .as_ref()
            .is_some_and(|d| matches!(d.recipe, DerivedRecipe::MakeValidV1 { .. }))
        {
            return "Repair geometry";
        }
        if self.before.is_some() {
            "Rerun vector extract"
        } else {
            "Extract vector features"
        }
    }
}

impl Command for Publish {
    fn label(&self) -> String {
        self.title().into()
    }

    fn touches_data(&self) -> bool {
        true
    }

    fn changes(&self) -> ChangeSet {
        let mut set = ChangeSet::layer(self.after.id, ChangeFacet::Tree);
        set.add_layer(self.after.id, ChangeFacet::Data);
        if self.before.is_none() {
            set.add_parents([None]);
        }
        set
    }

    fn apply(&mut self, project: &mut Project) -> Result<(), CommandError> {
        let id = self.after.id;
        if project.layer(id) != self.before.as_ref() {
            return Err(CommandError::Other("The vector destination changed".into()));
        }
        if let Some(current) = project.layer_mut(id) {
            *current = self.after.clone();
        } else {
            project
                .attach(None, usize::MAX, self.after.clone())
                .map_err(|_| CommandError::Other("Missing result destination".into()))?;
        }
        Ok(())
    }

    fn revert(&mut self, project: &mut Project) -> Result<(), CommandError> {
        let id = self.after.id;
        if project.layer(id) != Some(&self.after) {
            return Err(CommandError::Other(
                "The vector layer changed before Undo".into(),
            ));
        }
        if let Some(before) = &self.before {
            *project
                .layer_mut(id)
                .ok_or(CommandError::LayerNotFound(id))? = before.clone();
        } else {
            project.detach(id).ok_or(CommandError::LayerNotFound(id))?;
        }
        Ok(())
    }
}

impl Session {
    pub(super) fn publish_vector_revision<D: Clone>(
        &mut self,
        generation: PreparedDerivedVector<D>,
        command: Publish,
        operation_id: String,
        control: &CommitControl,
        cancel: &AtomicBool,
    ) -> Result<(), SessionError> {
        let table = generation.table().to_owned();
        let publication = PreparedGenerationPublication::new(generation);
        let mut transaction = publication.clone();
        let outcome = self.history.transaction_for_with_job_publication(
            &mut self.project,
            command.title(),
            Some(operation_id),
            Some(control),
            |history, project| {
                history.execute(project, Box::new(command))?;
                check_cancel(cancel)?;
                transaction.commit()?;
                check_cancel(cancel)
            },
            || publication.retain(),
        );
        if outcome.is_err() && referenced_generation_tables(&self.project).contains(&table) {
            // Actual partial application after failed compensation must keep
            // reachable data for recovery, even though the job failed.
            publication.retain();
        }
        drop(transaction);
        drop(publication);
        self.after_history();
        outcome?;
        Ok(())
    }

    pub fn insert_derived(
        &mut self,
        prepared: PreparedDerived,
    ) -> Result<DerivedResult, SessionError> {
        let PreparedDerived {
            generation,
            raster_stamp,
            report,
            layer,
            data_revision,
            incarnation,
            cancel,
        } = prepared;
        check_cancel(&cancel)?;
        if self.agent_document_control().incarnation_id().to_string() != incarnation
            || self.database().map(Database::id) != Some(generation.database_id())
        {
            return Err(invalid("This preview belongs to another document session"));
        }
        if let Some(previous) = self.committed_extract(&report)? {
            return Ok(previous);
        }
        if self.revision() != report.revision
            || self.data_revision != data_revision
            || self.history.is_open()
        {
            return Err(invalid(
                "The document changed. Review a new extract preview",
            ));
        }
        if !report.conflicts.is_empty() {
            return Err(invalid(report.conflicts.join(" ")));
        }
        self.check_unlocked(report.request.source)?;
        if let Some(sample) = &report.sample {
            let id = sample.recipe.options.raster;
            self.check_unlocked(id)?;
            let before = raster_stamp
                .as_ref()
                .ok_or_else(|| invalid("Missing raster snapshot"))?;
            let input = self.preparation_input(id)?;
            if !crate::terrain_assets::same_file_state(
                before,
                &crate::raster_prepare::stamp(&input.path)?,
            ) || carto_data::raster_preparation::inspect(&input.path)? != sample.recipe.input
            {
                return Err(invalid(
                    "Raster changed. Review fresh samples before adding them.",
                ));
            }
        }
        if let Some(other) = report
            .request
            .process
            .as_ref()
            .and_then(|p| p.operation.other())
        {
            self.check_unlocked(other.layer)?;
        }
        let before = if let Some(id) = report.request.replace {
            self.check_unlocked(id)?;
            Some(
                self.project
                    .layer(id)
                    .ok_or_else(|| SessionError::LayerNotFound(id.to_string()))?
                    .clone(),
            )
        } else {
            None
        };
        let control = CommitControl::default();
        let stop = control.clone();
        let token = Arc::clone(&cancel);
        let spec = JobSpec::import("data.derived.apply", JobRequest::default())
            .labelled(if report.sample.is_some() {
                "Publish point samples"
            } else if report.request.process.is_some() {
                "Publish spatial result"
            } else if report.request.repair {
                "Publish geometry repair"
            } else {
                "Publish vector extract"
            })
            .for_layer(layer.id)
            .run_inline()
            .on_cancel(move || {
                stop.stop();
                token.store(true, Ordering::Release);
            });
        let JobTicket::New(job) = self.register_job_with_read_cancellation(spec, &cancel)? else {
            return Err(invalid("The extract could not be registered"));
        };
        let id = layer.id;
        let result = (|| {
            job.start_unless_cancelled(&|| cancel.load(Ordering::Acquire))?;
            check_cancel(&cancel)?;
            let command = Publish {
                before,
                after: layer,
            };
            self.publish_vector_revision(
                generation,
                command,
                report.operation_id.clone(),
                &control,
                &cancel,
            )?;
            Ok(DerivedResult { layer: id, report })
        })();
        let value = result
            .as_ref()
            .ok()
            .map(|_| serde_json::json!({"layer_id": id}));
        job.finish(result, vec![], value)
    }
}
