use super::VisibilitySettings;
use crate::Project;
use crate::command::{ChangeFacet, ChangeSet, Command, CommandError, WriteTarget};

/// Publish one complete declaration. Immutable before/after values are kept
/// with the command so a stale retry or failed rollback cannot replace a newer
/// declaration. Source layers, layout and database rows are never written.
#[derive(Debug)]
pub struct SetVisibilitySettings {
    previous: Option<VisibilitySettings>,
    next: VisibilitySettings,
}

impl SetVisibilitySettings {
    pub fn new(previous: Option<VisibilitySettings>, next: VisibilitySettings) -> Self {
        Self { previous, next }
    }
}

impl Command for SetVisibilitySettings {
    fn changes(&self) -> ChangeSet {
        ChangeSet::document(ChangeFacet::Document)
    }

    fn write_targets(&self) -> Vec<WriteTarget> {
        vec![WriteTarget {
            layer_id: None,
            path: "/visibility".into(),
        }]
    }

    fn label(&self) -> String {
        "Set visibility assumptions".into()
    }

    fn apply(&mut self, project: &mut Project) -> Result<(), CommandError> {
        self.next
            .validate()
            .map_err(|e| CommandError::Other(e.to_string()))?;
        if project.visibility != self.previous {
            return Err(CommandError::Other(
                "Visibility assumptions changed; inspect them again before applying.".into(),
            ));
        }
        // Save As forks the document ID but preserves its analysis and undo stack.
        // On replay the analysis ID comes from the command's original declaration.
        let (id, revision) = self
            .previous
            .as_ref()
            .map_or((self.next.analysis_id, Some(1)), |old| {
                (old.analysis_id, old.revision.checked_add(1))
            });
        if self.next.analysis_id != id || Some(self.next.revision) != revision {
            return Err(CommandError::Other("Visibility assumptions require the same analysis ID and the next settings revision.".into()));
        }
        project.set_visibility(Some(self.next.clone()));
        Ok(())
    }

    fn revert(&mut self, project: &mut Project) -> Result<(), CommandError> {
        if project.visibility.as_ref() != Some(&self.next) {
            return Err(CommandError::Other(
                "The visibility assumptions changed since this edit.".into(),
            ));
        }
        project.set_visibility(self.previous.clone());
        Ok(())
    }
}
