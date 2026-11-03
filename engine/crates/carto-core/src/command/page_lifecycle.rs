//! Reorder pages and keep per-frame representation edits with their frame.
use super::{ChangeFacet, ChangeSet, Command, CommandError, WriteTarget};
use crate::art::{ArtId, PageId};
use crate::feature_override::{FeatureOverrides, FeatureScope};
use crate::{LayerId, Project};
use std::collections::BTreeMap;

#[derive(Debug)]
pub struct MovePage {
    pub page: PageId,
    pub index: usize,
    pub previous: usize,
}

impl MovePage {
    fn place(&self, project: &mut Project, from: usize, to: usize) -> Result<(), CommandError> {
        if project.pages.get(from).map(|page| page.id) != Some(self.page)
            || to >= project.pages.len()
        {
            return Err(CommandError::Other("Page order has changed".into()));
        }
        let page = project.pages.remove(from);
        project.pages.insert(to, page);
        Ok(())
    }
}

impl Command for MovePage {
    fn changes(&self) -> ChangeSet {
        ChangeSet::document(ChangeFacet::Page)
    }
    fn label(&self) -> String {
        "Reorder pages".into()
    }
    fn apply(&mut self, project: &mut Project) -> Result<(), CommandError> {
        self.place(project, self.previous, self.index)
    }
    fn revert(&mut self, project: &mut Project) -> Result<(), CommandError> {
        self.place(project, self.index, self.previous)
    }
}

/// Swap just the affected layer's representation records. Page lifecycle edits
/// include both active appearances and parked source-refresh conflicts.
#[derive(Debug)]
pub struct SetFrameScopes {
    layer: LayerId,
    alternate: FeatureOverrides,
}

impl SetFrameScopes {
    /// Entries map the old frame to its copy, replacement, or removal. A
    /// retarget collision is refused before changing either frame's edits.
    pub fn prepare(
        layer: &crate::Layer,
        targets: &BTreeMap<ArtId, Option<ArtId>>,
        duplicate: bool,
    ) -> Result<Option<Self>, CommandError> {
        let old = &layer.feature_overrides;
        if !old.frames.keys().any(|id| targets.contains_key(id))
            && !old
                .conflicts
                .iter()
                .any(|c| matches!(c.scope, FeatureScope::Frame(id) if targets.contains_key(&id)))
        {
            return Ok(None);
        }
        // An active edit and its parked source-refresh record can legitimately
        // have the same key. Moving another frame's edit onto either one would
        // make the conflict inspector compare unrelated edits.
        if !duplicate && !old.conflicts.is_empty() {
            let destination = |frame: ArtId| targets.get(&frame).copied().unwrap_or(Some(frame));
            let held: BTreeMap<_, _> = old
                .conflicts
                .iter()
                .filter_map(|c| {
                    let FeatureScope::Frame(source) = c.scope else {
                        return None;
                    };
                    Some(((destination(source)?, c.key.as_str()), source))
                })
                .collect();
            for (source, active) in &old.frames {
                if let Some(target) = destination(*source)
                    && let Some(key) = active.keys().find(|key| {
                        held.get(&(target, key.as_str()))
                            .is_some_and(|owner| owner != source)
                    })
                {
                    return Err(CommandError::Other(format!(
                        "A different frame already has an active or held edit for “{key}” on “{}”",
                        layer.name
                    )));
                }
            }
        }
        let mut next = old.clone();
        if !duplicate {
            next.frames.retain(|id, _| !targets.contains_key(id));
            next.conflicts.retain(
                |c| !matches!(c.scope, FeatureScope::Frame(id) if targets.contains_key(&id)),
            );
        }
        for (source, entries) in &old.frames {
            let Some(Some(target)) = targets.get(source) else {
                continue;
            };
            let destination = next.frames.entry(*target).or_default();
            for (key, value) in entries {
                if destination.insert(key.clone(), value.clone()).is_some() {
                    return Err(CommandError::Other(format!(
                        "Target frame already has an override for “{key}” on “{}”",
                        layer.name
                    )));
                }
            }
        }
        for conflict in &old.conflicts {
            if let FeatureScope::Frame(source) = conflict.scope
                && let Some(Some(target)) = targets.get(&source)
            {
                let mut copy = conflict.clone();
                copy.scope = FeatureScope::Frame(*target);
                next.conflicts.push(copy);
            }
        }
        // validate_for also rejects any two held edits with the same target and key.
        if next.is_empty() {
            next.key_column = None;
        }
        next.validate_for(&layer.kind)
            .map_err(CommandError::Other)?;
        Ok(Some(Self {
            layer: layer.id,
            alternate: next,
        }))
    }

    fn swap(&mut self, project: &mut Project) -> Result<(), CommandError> {
        let layer = project
            .layer_mut(self.layer)
            .ok_or(CommandError::LayerNotFound(self.layer))?;
        std::mem::swap(&mut layer.feature_overrides, &mut self.alternate);
        project.refresh_schema_version();
        Ok(())
    }
}

impl Command for SetFrameScopes {
    fn write_targets(&self) -> Vec<WriteTarget> {
        vec![WriteTarget {
            layer_id: Some(self.layer),
            path: "/feature_overrides".into(),
        }]
    }
    fn changes(&self) -> ChangeSet {
        let mut changes = ChangeSet::layer(self.layer, ChangeFacet::Style);
        changes.document.insert(ChangeFacet::Page);
        changes
    }
    fn label(&self) -> String {
        "Update frame representation edits".into()
    }
    fn apply(&mut self, project: &mut Project) -> Result<(), CommandError> {
        self.swap(project)
    }
    fn revert(&mut self, project: &mut Project) -> Result<(), CommandError> {
        self.swap(project)
    }
}
