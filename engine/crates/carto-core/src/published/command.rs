//! Undoable Reader profile edits (PM-21). Undo restores the original order.
use uuid::Uuid;

use super::profile::{PublishProfile, validate_profiles};
use crate::Project;
use crate::command::{ChangeFacet, ChangeSet, Command, CommandError, WriteTarget};

fn target(id: Uuid) -> Vec<WriteTarget> {
    vec![WriteTarget {
        layer_id: None,
        path: format!("/publish_profiles/{id}"),
    }]
}

fn install(project: &mut Project, next: Vec<PublishProfile>) -> Result<(), CommandError> {
    validate_profiles(&next).map_err(CommandError::Other)?;
    // Like adding a scene, adding the first profile can cross the schema
    // threshold at which the project reader requires derived identities.
    if !next.is_empty() {
        crate::derived::validate_identities(&project.layers).map_err(CommandError::Other)?;
    }
    project.publish_profiles = next;
    project.refresh_schema_version();
    Ok(())
}

#[derive(Debug)]
pub struct SetPublishProfile {
    profile: PublishProfile,
    previous: Option<PublishProfile>,
}

impl SetPublishProfile {
    pub fn new(profile: PublishProfile) -> Self {
        Self {
            profile,
            previous: None,
        }
    }
}

impl Command for SetPublishProfile {
    fn label(&self) -> String {
        format!("Save publish profile “{}”", self.profile.name)
    }

    fn changes(&self) -> ChangeSet {
        ChangeSet::document(ChangeFacet::Document)
    }

    fn write_targets(&self) -> Vec<WriteTarget> {
        target(self.profile.id)
    }

    fn apply(&mut self, project: &mut Project) -> Result<(), CommandError> {
        let mut profiles = project.publish_profiles.clone();
        let previous = if let Some(item) = profiles.iter_mut().find(|p| p.id == self.profile.id) {
            Some(std::mem::replace(item, self.profile.clone()))
        } else {
            profiles.push(self.profile.clone());
            None
        };
        install(project, profiles)?;
        self.previous = previous;
        Ok(())
    }

    fn revert(&mut self, project: &mut Project) -> Result<(), CommandError> {
        let mut profiles = project.publish_profiles.clone();
        let index = profiles
            .iter()
            .position(|p| p == &self.profile)
            .ok_or_else(|| CommandError::Other("The saved publish profile changed.".into()))?;
        if let Some(previous) = &self.previous {
            profiles[index] = previous.clone();
        } else {
            profiles.remove(index);
        }
        install(project, profiles)
    }
}

#[derive(Debug)]
pub struct RemovePublishProfile {
    id: Uuid,
    previous: Option<(usize, PublishProfile)>,
}

impl RemovePublishProfile {
    pub fn new(id: Uuid) -> Self {
        Self { id, previous: None }
    }
}

impl Command for RemovePublishProfile {
    fn label(&self) -> String {
        "Remove publish profile".into()
    }

    fn changes(&self) -> ChangeSet {
        ChangeSet::document(ChangeFacet::Document)
    }

    fn write_targets(&self) -> Vec<WriteTarget> {
        target(self.id)
    }

    fn apply(&mut self, project: &mut Project) -> Result<(), CommandError> {
        let profiles = &mut project.publish_profiles;
        let index = profiles
            .iter()
            .position(|p| p.id == self.id)
            .ok_or_else(|| {
                CommandError::Other(format!("Publish profile {} not found.", self.id))
            })?;
        self.previous = Some((index, profiles.remove(index)));
        project.refresh_schema_version();
        Ok(())
    }

    fn revert(&mut self, project: &mut Project) -> Result<(), CommandError> {
        let mut profiles = project.publish_profiles.clone();
        let (index, profile) = self
            .previous
            .as_ref()
            .filter(|(i, _)| *i <= profiles.len())
            .ok_or_else(|| CommandError::Other("No publish profile to restore.".into()))?;
        profiles.insert(*index, profile.clone());
        install(project, profiles)
    }
}
