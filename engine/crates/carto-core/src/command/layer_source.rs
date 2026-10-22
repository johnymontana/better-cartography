//! Replace a catalog layer's table and source record together (#360): what
//! a refresh publishes. The name was reserved by #57.
use std::collections::BTreeMap;

use super::{ChangeFacet, ChangeSet, Command, CommandError};
use crate::project::{LabelOverride, LayerId, LayerKind, VectorSource};
use crate::{LayerSource, Project};

/// Point vector layer `id` at `table`, record `source` as where its data
/// came from, and replace its label overrides (re-keyed to the new table's
/// rowids), as one step; revert restores all three. Only a layer reading a
/// table of the project database can be repointed: tiles, files and other
/// kinds are refused. The old table stays in the database, so Undo reads
/// exactly the rows it read before.
#[derive(Debug)]
pub struct SetLayerSource {
    pub id: LayerId,
    pub table: String,
    pub source: Option<LayerSource>,
    pub label_overrides: BTreeMap<i64, LabelOverride>,
    /// What `apply` replaced, once applied.
    previous: Option<Previous>,
    /// The layer's name, for the Undo label.
    name: Option<String>,
}

#[derive(Debug)]
struct Previous {
    table: String,
    source: Option<LayerSource>,
    label_overrides: BTreeMap<i64, LabelOverride>,
}

impl SetLayerSource {
    pub fn new(
        id: LayerId,
        table: impl Into<String>,
        source: Option<LayerSource>,
        label_overrides: BTreeMap<i64, LabelOverride>,
    ) -> Self {
        SetLayerSource {
            id,
            table: table.into(),
            source,
            label_overrides,
            previous: None,
            name: None,
        }
    }

    /// Put `next` on layer `id`, returning what it had and its name.
    fn swap(
        project: &mut Project,
        id: LayerId,
        next: Previous,
    ) -> Result<(Previous, String), CommandError> {
        let layer = project
            .layer_mut(id)
            .ok_or(CommandError::LayerNotFound(id))?;
        let name = layer.name.clone();
        let LayerKind::Vector {
            source: VectorSource::Table { table, .. },
            label_overrides,
            ..
        } = &mut layer.kind
        else {
            return Err(CommandError::Other(format!(
                "layer “{name}” does not read a table of the project database"
            )));
        };
        let previous = Previous {
            table: std::mem::replace(table, next.table),
            label_overrides: std::mem::replace(label_overrides, next.label_overrides),
            source: std::mem::replace(&mut layer.source, next.source),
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
        let next = Previous {
            table: self.table.clone(),
            source: self.source.clone(),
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
        let changes = SetLayerSource::new(id, "x", None, BTreeMap::new()).changes();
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
        let mut command = SetLayerSource::new(id, "t", None, BTreeMap::new());
        assert!(command.apply(&mut project).is_err());
        assert_eq!(serde_json::to_string(&project).unwrap(), before);
        let mut missing = SetLayerSource::new(LayerId::new(), "t", None, BTreeMap::new());
        assert!(matches!(
            missing.apply(&mut project),
            Err(CommandError::LayerNotFound(_))
        ));
    }
}
