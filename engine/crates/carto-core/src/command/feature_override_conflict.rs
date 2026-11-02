//! Resolve one feature override a refresh held back (#883) as one undo
//! step: keep it (inactive, the decision recorded), relink it to another
//! key of the same scope, where it draws again, or reset it (delete it).
//! The caller (`carto_session`'s `feature_override_resolve`) checks the
//! new key names exactly one feature before it executes the command.

use super::{ChangeFacet, ChangeSet, Command, CommandError, WriteTarget};
use crate::feature_override::{FeatureOverrideConflict, FeatureOverrides, FeatureScope};
use crate::project::{LayerId, LayerKind, Project};

/// What to do with a held-back override.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConflictResolution {
    /// Leave it inactive and record that this was decided.
    Keep,
    /// Make it the active override of key `to` in its scope.
    Relink { to: String },
    /// Delete it.
    Reset,
}

/// Resolve the conflict of `key` in `scope` of vector layer `layer`.
/// Refused, with nothing changed, when there is no such conflict, and for
/// a relink when `to` already has an override in the scope. Revert puts
/// the conflict back where it was, and the layer's key column with it.
#[derive(Debug)]
pub struct ResolveFeatureOverrideConflict {
    pub layer: LayerId,
    pub scope: FeatureScope,
    pub key: String,
    pub resolution: ConflictResolution,
    /// The conflict, its position and the key column, once applied.
    previous: Option<(usize, FeatureOverrideConflict, Option<String>)>,
}

impl ResolveFeatureOverrideConflict {
    pub fn new(
        layer: LayerId,
        scope: FeatureScope,
        key: impl Into<String>,
        resolution: ConflictResolution,
    ) -> Self {
        ResolveFeatureOverrideConflict {
            layer,
            scope,
            key: key.into(),
            resolution,
            previous: None,
        }
    }
}

fn overrides_mut(
    project: &mut Project,
    id: LayerId,
) -> Result<&mut FeatureOverrides, CommandError> {
    let layer = project
        .layer_mut(id)
        .ok_or(CommandError::LayerNotFound(id))?;
    if !matches!(layer.kind, LayerKind::Vector { .. }) {
        return Err(CommandError::Other(format!(
            "layer “{}” is not a vector layer",
            layer.name
        )));
    }
    Ok(&mut layer.feature_overrides)
}

impl Command for ResolveFeatureOverrideConflict {
    fn write_targets(&self) -> Vec<WriteTarget> {
        let mut targets = vec![WriteTarget {
            layer_id: Some(self.layer),
            path: "/feature_overrides/conflicts".into(),
        }];
        if let ConflictResolution::Relink { .. } = self.resolution {
            let scope = match self.scope {
                FeatureScope::Layer => "layer".to_string(),
                FeatureScope::Frame(id) => id.to_string(),
            };
            targets.push(WriteTarget {
                layer_id: Some(self.layer),
                path: format!("/feature_overrides/{scope}"),
            });
        }
        WriteTarget::canonical(targets)
    }

    /// The layer's style (the overrides it lists, and what a relink
    /// draws), and for a relink in a frame the pages too.
    fn changes(&self) -> ChangeSet {
        let mut set = ChangeSet::layer(self.layer, ChangeFacet::Style);
        if let (ConflictResolution::Relink { .. }, FeatureScope::Frame(_)) =
            (&self.resolution, self.scope)
        {
            set.document.insert(ChangeFacet::Page);
        }
        set
    }

    fn label(&self) -> String {
        match self.resolution {
            ConflictResolution::Keep => "Keep feature override".into(),
            ConflictResolution::Relink { .. } => "Relink feature override".into(),
            ConflictResolution::Reset => "Reset feature override".into(),
        }
    }

    fn apply(&mut self, project: &mut Project) -> Result<(), CommandError> {
        let overrides = overrides_mut(project, self.layer)?;
        let Some(index) = overrides.conflict_index(self.scope, &self.key) else {
            return Err(CommandError::Other(format!(
                "feature “{}” has no held-back override in scope {}",
                self.key,
                self.scope.name()
            )));
        };
        let column = overrides.key_column.clone();
        let conflict = overrides.conflicts[index].clone();
        match &self.resolution {
            ConflictResolution::Keep => overrides.conflicts[index].kept = true,
            ConflictResolution::Relink { to } => {
                if conflict.feature_override.geometry.is_some() {
                    return Err(CommandError::Other("inspect the new source geometry and explicitly re-edit its vertices before linking a path".into()));
                }
                if overrides.get(self.scope, to).is_some() {
                    return Err(CommandError::Other(format!(
                        "feature “{to}” already has an override in scope {}",
                        self.scope.name()
                    )));
                }
                overrides.conflicts.remove(index);
                overrides.set(self.scope, to, Some(conflict.feature_override.clone()));
            }
            ConflictResolution::Reset => {
                overrides.conflicts.remove(index);
            }
        }
        // As for `SetFeatureOverride`: no key column without overrides.
        if overrides.is_empty() {
            overrides.key_column = None;
        }
        self.previous = Some((index, conflict, column));
        Ok(())
    }

    fn revert(&mut self, project: &mut Project) -> Result<(), CommandError> {
        let overrides = overrides_mut(project, self.layer)?;
        if let Some((index, conflict, column)) = self.previous.take() {
            match &self.resolution {
                ConflictResolution::Keep => {
                    if let Some(c) = overrides.conflicts.get_mut(index) {
                        *c = conflict;
                    }
                }
                ConflictResolution::Relink { to } => {
                    overrides.set(self.scope, to, None);
                    overrides.conflicts.insert(index, conflict);
                }
                ConflictResolution::Reset => overrides.conflicts.insert(index, conflict),
            }
            overrides.key_column = column;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::art::ArtId;
    use crate::command::History;
    use crate::feature_override::{FeatureOverride, FeatureOverrideConflictReason};
    use crate::project::{Layer, VectorSource};
    use crate::style::Color;
    use crate::{Crs, VectorStyle};

    fn content(p: &Project) -> Project {
        Project {
            revision: 0,
            ..p.clone()
        }
    }

    fn conflict(scope: FeatureScope, key: &str) -> FeatureOverrideConflict {
        FeatureOverrideConflict {
            scope,
            key: key.into(),
            reason: FeatureOverrideConflictReason::Orphaned,
            from_release: "v1".into(),
            feature_override: FeatureOverride {
                fill: Some(Color::rgb(0xcc, 0, 0)),
                ..FeatureOverride::default()
            },
            kept: false,
        }
    }

    /// A layer whose overrides are keyed by `id`, with an active override
    /// on B and conflicts on C (layer-wide) and A (in a frame).
    fn sample() -> (Project, LayerId, ArtId) {
        let mut layer = Layer::vector(
            "Places",
            VectorSource::Table {
                table: "places".into(),
                geometry_column: "geom".into(),
                crs: Crs::default(),
                derived: None,
            },
            VectorStyle::default(),
        );
        let frame = ArtId::new();
        let o = &mut layer.feature_overrides;
        o.key_column = Some("id".into());
        o.set(FeatureScope::Layer, "B", Some(FeatureOverride::default()));
        o.push_conflict(conflict(FeatureScope::Layer, "C"));
        o.push_conflict(conflict(FeatureScope::Frame(frame), "A"));
        let id = layer.id;
        let mut p = Project::new("Conflicts");
        p.layers.push(layer);
        (p, id, frame)
    }

    /// Keep, relink and reset are each one step whose undo restores the
    /// project exactly and whose redo repeats it.
    #[test]
    fn keep_relink_and_reset_undo_and_redo_exactly() {
        let (mut p, id, frame) = sample();
        let mut h = History::new();
        let steps: Vec<(Box<dyn Command>, &str)> = vec![
            (
                Box::new(ResolveFeatureOverrideConflict::new(
                    id,
                    FeatureScope::Layer,
                    "C",
                    ConflictResolution::Keep,
                )),
                "Keep feature override",
            ),
            (
                Box::new(ResolveFeatureOverrideConflict::new(
                    id,
                    FeatureScope::Frame(frame),
                    "A",
                    ConflictResolution::Relink { to: "D".into() },
                )),
                "Relink feature override",
            ),
            (
                Box::new(ResolveFeatureOverrideConflict::new(
                    id,
                    FeatureScope::Layer,
                    "C",
                    ConflictResolution::Reset,
                )),
                "Reset feature override",
            ),
        ];
        let mut states = vec![content(&p)];
        for (step, label) in steps {
            h.execute(&mut p, step).unwrap();
            assert_eq!(h.undo_label(), Some(label));
            states.push(content(&p));
        }
        let o = &p.layer(id).unwrap().feature_overrides;
        assert!(o.conflicts.is_empty());
        assert!(o.get(FeatureScope::Frame(frame), "D").is_some());
        assert!(states[1].layer(id).unwrap().feature_overrides.conflicts[0].kept);
        for state in states.iter().rev().skip(1) {
            h.undo(&mut p).unwrap();
            assert_eq!(&content(&p), state);
        }
        for state in states.iter().skip(1) {
            h.redo(&mut p).unwrap();
            assert_eq!(&content(&p), state);
        }
        // A relink in a frame changes the pages; keep and reset only the
        // layer's style.
        let relink = ResolveFeatureOverrideConflict::new(
            id,
            FeatureScope::Frame(frame),
            "A",
            ConflictResolution::Relink { to: "D".into() },
        );
        assert!(relink.changes().document.contains(&ChangeFacet::Page));
        let keep = ResolveFeatureOverrideConflict::new(
            id,
            FeatureScope::Layer,
            "C",
            ConflictResolution::Keep,
        );
        assert!(keep.changes().document.is_empty());
    }

    /// A relink onto a key that has an override, and a conflict that does
    /// not exist, are refused with nothing changed; resetting the last
    /// override drops the key column, and undo puts it back.
    #[test]
    fn refusals_change_nothing_and_the_key_column_follows() {
        let (mut p, id, _) = sample();
        let before = content(&p);
        for mut command in [
            ResolveFeatureOverrideConflict::new(
                id,
                FeatureScope::Layer,
                "C",
                ConflictResolution::Relink { to: "B".into() },
            ),
            ResolveFeatureOverrideConflict::new(
                id,
                FeatureScope::Layer,
                "Z",
                ConflictResolution::Reset,
            ),
        ] {
            assert!(command.apply(&mut p).is_err());
            assert_eq!(content(&p), before);
        }
        let mut h = History::new();
        let o = &mut p.layer_mut(id).unwrap().feature_overrides;
        o.set(FeatureScope::Layer, "B", None);
        o.conflicts.truncate(1);
        let one = content(&p);
        h.execute(
            &mut p,
            Box::new(ResolveFeatureOverrideConflict::new(
                id,
                FeatureScope::Layer,
                "C",
                ConflictResolution::Reset,
            )),
        )
        .unwrap();
        let o = &p.layer(id).unwrap().feature_overrides;
        assert!(o.is_empty());
        assert_eq!(o.key_column, None);
        h.undo(&mut p).unwrap();
        assert_eq!(content(&p), one);
    }
}
