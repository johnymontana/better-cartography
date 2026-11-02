//! A single History command owns the model and all generated layers. A
//! private preparation keeps cleanup armed through final Stop/Close admission.
use super::*;
use carto_core::{
    Project,
    command::{Command, CommandError},
};
/// Implemented by an operation's worker-owned SQL transaction or staged
/// managed files. None of these calls is a second document history.
pub trait StagedResult: Send {
    fn commit_stage(&mut self) -> Result<(), SessionError>;
    fn retain_stage(&mut self);
}
impl StagedResult for PreparedExtract {
    fn commit_stage(&mut self) -> Result<(), SessionError> {
        Ok(self.commit()?)
    }
    fn retain_stage(&mut self) {
        self.retain()
    }
}
/// Files are staged in an independent store until final document admission.
pub struct StagedResultAssets {
    pub store: crate::TerrainAssetStore,
    pub files: Vec<carto_core::terrain::ManagedTerrainFile>,
}
/// The normal undoable Command plus private storage and, optionally, file leases.
pub struct StagedDatabase {
    pub database: Database,
    pub linked: Database,
}
pub struct StagedEdit {
    pub database: Option<StagedDatabase>,
    pub operation_id: ResultId,
    pub command: Box<dyn Command>,
    pub stage: Box<dyn StagedResult>,
    pub assets: Option<StagedResultAssets>,
}
struct Owner<'a> {
    stage: Box<dyn StagedResult>,
    keep: &'a std::cell::Cell<bool>,
}
impl Drop for Owner<'_> {
    fn drop(&mut self) {
        if self.keep.get() {
            self.stage.retain_stage()
        }
    }
}

struct Publish {
    label: String,
    old: Option<DerivedResult>,
    new: DerivedResult,
    layers: Vec<(Option<Layer>, Layer)>,
}
impl std::fmt::Debug for Publish {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("PublishResult").field(&self.new.id).finish()
    }
}
impl Command for Publish {
    fn label(&self) -> String {
        self.label.clone()
    }
    fn touches_data(&self) -> bool {
        true
    }
    fn apply(&mut self, p: &mut Project) -> Result<(), CommandError> {
        if p.derived_results.get(&self.new.id) != self.old.as_ref()
            || self
                .layers
                .iter()
                .any(|(old, new)| p.layer(new.id) != old.as_ref())
        {
            return Err(CommandError::Other(
                "Result or output changed before publication".into(),
            ));
        }
        for (old, new) in &self.layers {
            if old.is_some() {
                *p.layer_mut(new.id).expect("verified output") = new.clone();
            } else {
                p.layers.push(new.clone())
            }
        }
        p.derived_results.insert(self.new.id, self.new.clone());
        Ok(())
    }
    fn revert(&mut self, p: &mut Project) -> Result<(), CommandError> {
        if p.derived_results.get(&self.new.id) != Some(&self.new)
            || self
                .layers
                .iter()
                .any(|(_, new)| p.layer(new.id) != Some(new))
        {
            return Err(CommandError::Other(
                "Result or output changed before Undo".into(),
            ));
        }
        for (old, new) in &self.layers {
            if let Some(old) = old {
                *p.layer_mut(new.id).expect("verified output") = old.clone()
            } else {
                p.detach(new.id);
            }
        }
        if let Some(old) = &self.old {
            p.derived_results.insert(old.id, old.clone());
        } else {
            p.derived_results.remove(&self.new.id);
        }
        Ok(())
    }
}

impl Session {
    /// Called at publish time under the Session owner. Sources and all target
    /// layers are fenced again here; lengthy evaluation happened off this lock.
    pub fn publish_derived_result(
        &mut self,
        lease: &ResultLease,
        descriptor: DerivedResult,
        layers: Vec<Layer>,
        stage: Box<dyn StagedResult>,
        assets: Option<StagedResultAssets>,
        verify_inputs: impl FnOnce() -> Result<(), SessionError>,
    ) -> Result<(), SessionError> {
        lease.check(self)?;
        descriptor.validate().map_err(error)?;
        let mut registry = self.project.derived_results.clone();
        let old = registry.insert(descriptor.id, descriptor.clone());
        carto_core::derived::validate_index(&registry).map_err(error)?;
        let declared: BTreeSet<_> = descriptor
            .outputs
            .iter()
            .filter_map(|o| o.layer_id)
            .collect();
        let incoming: BTreeSet<_> = layers.iter().map(|l| l.id).collect();
        if declared != incoming
            || incoming.len() != layers.len()
            || layers
                .iter()
                .any(|l| matches!(l.kind, LayerKind::Group { .. }))
        {
            return Err(error(
                "Materialized layers must match the declared, distinct output IDs",
            ));
        }
        let previous: BTreeSet<_> = old
            .iter()
            .flat_map(|r| r.outputs.iter().filter_map(|o| o.layer_id))
            .collect();
        if old.is_some() && incoming != previous {
            return Err(error(
                "Output identities changed; retain this result and create a separate result",
            ));
        }
        let mut changes = Vec::with_capacity(layers.len());
        for layer in layers {
            let entry = self.project.layer(layer.id);
            if previous.contains(&layer.id) != entry.is_some() {
                return Err(error(
                    "An output layer is missing or already belongs to another result",
                ));
            }
            if entry.is_some() {
                self.check_unlocked(layer.id)?;
            }
            changes.push((entry.cloned(), layer));
        }
        let run = descriptor.run_id;
        let id = descriptor.id;
        let label = format!(
            "{} {}",
            if old.is_some() { "Refresh" } else { "Create" },
            descriptor.name
        );
        let command = Box::new(Publish {
            label,
            old,
            new: descriptor,
            layers: changes,
        });
        self.publish_staged_command(
            lease,
            StagedEdit {
                database: None,
                operation_id: run,
                command,
                stage,
                assets,
            },
            verify_inputs,
            |project| {
                project
                    .derived_results
                    .get(&id)
                    .is_some_and(|r| r.run_id == run)
            },
        )
    }

    /// Common commit boundary for both an analysis and a local intake. Undo/
    /// redo reference immutable generations: only initial apply stages SQL or
    /// assets. Final admission performs pointer swaps, never file I/O.
    pub fn publish_staged_command(
        &mut self,
        lease: &ResultLease,
        edit: StagedEdit,
        verify_inputs: impl FnOnce() -> Result<(), SessionError>,
        still_referenced: impl FnOnce(&Project) -> bool,
    ) -> Result<(), SessionError> {
        lease.check(self)?;
        let StagedEdit {
            mut database,
            operation_id,
            command,
            stage,
            assets,
        } = edit;
        if operation_id.is_nil() {
            return Err(error("Missing operation identity"));
        }
        let mut adoption = assets
            .as_ref()
            .map(|a| self.terrain_assets.prepare_adoption(&a.store, &a.files))
            .transpose()?;
        let label = command.label();
        let keep = std::cell::Cell::new(false);
        let mut owner = Owner { stage, keep: &keep };
        let current_assets = &mut self.terrain_assets;
        // Acquire the DataLink guard outside the publication permit, just as a
        // vector import does. No SQL, file copy or destruction under the permit.
        let mut link = database.as_ref().map(|_| self.data.publication_slot());
        let slot = &mut self.db;
        let mut adopt = || {
            keep.set(true);
            let assets = adoption
                .take()
                .map(|store| std::mem::replace(current_assets, store));
            let old = database
                .take()
                .zip(link.take())
                .map(|(db, mut link)| (slot.replace(db.database), link.replace(db.linked)));
            (assets, old)
        };
        let outcome = self.history.transaction_for_with_job_publication(
            &mut self.project,
            label,
            Some(operation_id.to_string()),
            Some(&lease.gate),
            |history, project| {
                owner.stage.commit_stage()?;
                history.execute(project, command)?;
                verify_inputs()?;
                lease.capture.check()?;
                Ok::<(), SessionError>(())
            },
            &mut adopt,
        );
        if outcome.is_err() && still_referenced(&self.project) {
            // An actual failed compensation still references this generation.
            // Recover its storage without turning that failure into success.
            drop(adopt());
        }
        drop(link);
        drop(owner);
        self.after_history();
        outcome.map(|_| ())
    }
}
