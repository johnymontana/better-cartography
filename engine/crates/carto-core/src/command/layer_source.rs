//! Replace a catalog layer's table and source record together (#360): what
//! a refresh publishes. The name was reserved by #57.
use std::collections::BTreeMap;

use super::{ChangeFacet, ChangeSet, Command, CommandError, SetLayerProvenance};
use crate::project::{LabelOverride, LayerId, LayerKind, VectorSource};
use crate::{LayerSource, Project};

/// Point vector layer `id` at `table`, record `new` as where its data came
/// from, and replace its label overrides (re-keyed to the new table's
/// rowids), as one step; revert restores all three. Only a layer reading a
/// table of the project database can be repointed: tiles, files and other
/// kinds are refused. The old table stays in the database, so Undo reads
/// exactly the rows it read before.
///
/// Two commands write a layer's source record. [`SetLayerProvenance`] owns
/// a change of the record alone (Prepare Offline, #359, recording pinned
/// copies); this command owns a change of table, record and overrides
/// together (Refresh, #360), which must be one Undo step. Its record half
/// *is* a [`SetLayerProvenance`]: apply refuses, with the same error, a
/// layer whose record is no longer `old`, the record the caller read when it
/// prepared the change, so a stale refresh cannot overwrite a newer record
/// (a Prepare Offline that ran after the preview, say).
#[derive(Debug)]
pub struct SetLayerSource {
    pub id: LayerId,
    pub table: String,
    pub label_overrides: BTreeMap<i64, LabelOverride>,
    /// The record half: `old` to `new`, guarded on `old`.
    provenance: SetLayerProvenance,
    /// What `apply` replaced, once applied.
    previous: Option<Previous>,
    /// The layer's name, for the Undo label.
    name: Option<String>,
}

#[derive(Debug)]
struct Previous {
    table: String,
    label_overrides: BTreeMap<i64, LabelOverride>,
}

impl SetLayerSource {
    /// `old` is the layer's source record as the caller read it; `new`
    /// replaces it.
    pub fn new(
        id: LayerId,
        table: impl Into<String>,
        old: Option<LayerSource>,
        new: Option<LayerSource>,
        label_overrides: BTreeMap<i64, LabelOverride>,
    ) -> Self {
        SetLayerSource {
            id,
            table: table.into(),
            label_overrides,
            provenance: SetLayerProvenance {
                layer: id,
                old,
                new,
            },
            previous: None,
            name: None,
        }
    }

    /// The source record this command writes.
    pub fn source(&self) -> Option<&LayerSource> {
        self.provenance.new.as_ref()
    }

    /// Layer `id`'s table and overrides and its name, refused for a layer
    /// that does not read a table of the project database.
    fn table_of(
        project: &mut Project,
        id: LayerId,
    ) -> Result<(&mut String, &mut BTreeMap<i64, LabelOverride>, String), CommandError> {
        let layer = project
            .layer_mut(id)
            .ok_or(CommandError::LayerNotFound(id))?;
        let name = layer.name.clone();
        match &mut layer.kind {
            LayerKind::Vector {
                source: VectorSource::Table { table, .. },
                label_overrides,
                ..
            } => Ok((table, label_overrides, name)),
            _ => Err(CommandError::Other(format!(
                "layer “{name}” does not read a table of the project database"
            ))),
        }
    }

    /// Put `next` on layer `id`, returning what it had and its name.
    fn swap(
        project: &mut Project,
        id: LayerId,
        next: Previous,
    ) -> Result<(Previous, String), CommandError> {
        let (table, label_overrides, name) = Self::table_of(project, id)?;
        let previous = Previous {
            table: std::mem::replace(table, next.table),
            label_overrides: std::mem::replace(label_overrides, next.label_overrides),
        };
        Ok((previous, name))
    }
}

impl Command for SetLayerSource {
    fn changes(&self) -> ChangeSet {
        let mut set = ChangeSet::layer(self.id, ChangeFacet::Data);
        set.add_layer(self.id, ChangeFacet::Labels);
        set
    }

    fn touches_data(&self) -> bool {
        true
    }

    fn label(&self) -> String {
        match &self.name {
            Some(name) => format!("Refresh “{name}”"),
            None => "Refresh layer".into(),
        }
    }

    fn apply(&mut self, project: &mut Project) -> Result<(), CommandError> {
        // Refuse a layer without a table before the record changes, so any
        // refusal leaves the layer as it was.
        Self::table_of(project, self.id)?;
        self.provenance.apply(project)?;
        let next = Previous {
            table: self.table.clone(),
            label_overrides: self.label_overrides.clone(),
        };
        let (previous, name) = Self::swap(project, self.id, next)?;
        self.previous = Some(previous);
        self.name = Some(name);
        Ok(())
    }

    fn revert(&mut self, project: &mut Project) -> Result<(), CommandError> {
        if let Some(previous) = self.previous.take() {
            Self::swap(project, self.id, previous)?;
            self.provenance.revert(project)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Crs;
    use crate::command::History;
    use crate::project::Layer;
    use crate::style::VectorStyle;

    fn vector(table: &str) -> Layer {
        let mut layer = Layer::vector(
            "Places",
            VectorSource::Table {
                table: table.into(),
                geometry_column: "geom".into(),
                crs: Crs::WGS84,
                derived: None,
            },
            VectorStyle::default(),
        );
        layer.source = Some(LayerSource::Catalog {
            snapshot: serde_json::json!({"plan_id": "old"}),
        });
        if let LayerKind::Vector {
            label_overrides, ..
        } = &mut layer.kind
        {
            label_overrides.insert(
                3,
                LabelOverride {
                    text: Some("Three".into()),
                    ..LabelOverride::default()
                },
            );
        }
        layer
    }

    type State = (String, Option<LayerSource>, Vec<i64>);

    fn state(project: &Project, id: LayerId) -> State {
        let layer = project.layer(id).unwrap();
        let LayerKind::Vector {
            source: VectorSource::Table { table, .. },
            label_overrides,
            ..
        } = &layer.kind
        else {
            panic!("a table layer")
        };
        (
            table.clone(),
            layer.source.clone(),
            label_overrides.keys().copied().collect(),
        )
    }

    #[test]
    fn set_layer_source_applies_and_reverts_table_source_and_overrides() {
        let mut project = Project::new("Refresh");
        let layer = vector("places");
        let id = layer.id;
        project.layers.push(layer);
        let before = state(&project, id);
        let source = Some(LayerSource::Catalog {
            snapshot: serde_json::json!({"plan_id": "new"}),
        });
        let mut overrides = BTreeMap::new();
        overrides.insert(7, LabelOverride::default());
        let mut history = History::default();
        history
            .execute(
                &mut project,
                Box::new(SetLayerSource::new(
                    id,
                    "places_2",
                    before.1.clone(),
                    source.clone(),
                    overrides,
                )),
            )
            .unwrap();
        assert_eq!(history.undo_label(), Some("Refresh “Places”"));
        assert!(history.last_touched_data());
        let after: State = ("places_2".into(), source, vec![7]);
        assert_eq!(state(&project, id), after);
        history.undo(&mut project).unwrap();
        assert_eq!(state(&project, id), before);
        history.redo(&mut project).unwrap();
        assert_eq!(state(&project, id), after);
        let changes = SetLayerSource::new(id, "x", None, None, BTreeMap::new()).changes();
        assert_eq!(
            changes.layers[&id],
            [ChangeFacet::Labels, ChangeFacet::Data]
                .into_iter()
                .collect()
        );
    }

    #[test]
    fn set_layer_source_refuses_a_layer_without_a_table() {
        let mut project = Project::new("Refresh");
        let group = Layer::group("Group", Vec::new());
        let id = group.id;
        project.layers.push(group);
        let before = serde_json::to_string(&project).unwrap();
        let mut command = SetLayerSource::new(id, "t", None, None, BTreeMap::new());
        assert!(command.apply(&mut project).is_err());
        assert_eq!(serde_json::to_string(&project).unwrap(), before);
        let mut missing = SetLayerSource::new(LayerId::new(), "t", None, None, BTreeMap::new());
        assert!(matches!(
            missing.apply(&mut project),
            Err(CommandError::LayerNotFound(_))
        ));
    }

    #[test]
    fn set_layer_source_refuses_a_stale_source_record() {
        let mut project = Project::new("Refresh");
        let layer = vector("places");
        let id = layer.id;
        project.layers.push(layer);
        let before = state(&project, id);
        let mut stale = SetLayerSource::new(
            id,
            "places_2",
            Some(LayerSource::Catalog {
                snapshot: serde_json::json!({"plan_id": "elsewhere"}),
            }),
            None,
            BTreeMap::new(),
        );
        let error = stale.apply(&mut project).unwrap_err();
        assert!(
            error.to_string().contains("the layer's source changed"),
            "{error}"
        );
        assert_eq!(state(&project, id), before);
    }

    #[test]
    fn set_layer_provenance_and_set_layer_source_revert_cleanly_after_each_other() {
        let mut project = Project::new("Refresh");
        let layer = vector("places");
        let id = layer.id;
        project.layers.push(layer);
        let original = state(&project, id);
        let pinned = Some(LayerSource::Catalog {
            snapshot: serde_json::json!({"plan_id": "old", "pinned": true}),
        });
        let refreshed = Some(LayerSource::Catalog {
            snapshot: serde_json::json!({"plan_id": "new"}),
        });
        let mut history = History::default();
        // Prepare Offline records the pinned copies, then Refresh replaces
        // table, record and overrides from that record.
        history
            .execute(
                &mut project,
                Box::new(SetLayerProvenance {
                    layer: id,
                    old: original.1.clone(),
                    new: pinned.clone(),
                }),
            )
            .unwrap();
        let after_pin: State = ("places".into(), pinned.clone(), vec![3]);
        assert_eq!(state(&project, id), after_pin);
        history
            .execute(
                &mut project,
                Box::new(SetLayerSource::new(
                    id,
                    "places_2",
                    pinned.clone(),
                    refreshed.clone(),
                    BTreeMap::new(),
                )),
            )
            .unwrap();
        let after_refresh: State = ("places_2".into(), refreshed, vec![]);
        assert_eq!(state(&project, id), after_refresh);
        history.undo(&mut project).unwrap();
        assert_eq!(state(&project, id), after_pin);
        history.undo(&mut project).unwrap();
        assert_eq!(state(&project, id), original);
        history.redo(&mut project).unwrap();
        history.redo(&mut project).unwrap();
        assert_eq!(state(&project, id), after_refresh);
        // A Prepare Offline prepared against the record before the refresh
        // is refused, as a refresh prepared before it would be.
        let mut stale = SetLayerProvenance {
            layer: id,
            old: pinned,
            new: None,
        };
        assert!(stale.apply(&mut project).is_err());
        assert_eq!(state(&project, id), after_refresh);
    }
}
