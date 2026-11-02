//! Model-only terrain changes; native I/O and ownership admission happen before these commands.
use super::{ChangeFacet, ChangeSet, Command, CommandError};
use crate::{
    LayerKind, Project,
    terrain::{TerrainEdit, TerrainPreset},
};

#[derive(Debug)]
pub struct ApplyTerrainEdit(pub TerrainEdit);
impl Command for ApplyTerrainEdit {
    fn write_targets(&self) -> Vec<super::WriteTarget> {
        vec![super::WriteTarget {
            layer_id: Some(self.0.layer),
            path: "/terrain".into(),
        }]
    }
    fn changes(&self) -> ChangeSet {
        ChangeSet::layer(self.0.layer, ChangeFacet::Terrain)
    }
    fn label(&self) -> String {
        "Edit terrain".into()
    }
    fn apply(&mut self, project: &mut Project) -> Result<(), CommandError> {
        self.0.replacement.validate_storage().map_err(|e| {
            CommandError::Other(
                e.into_iter()
                    .map(|e| e.to_string())
                    .collect::<Vec<_>>()
                    .join("; "),
            )
        })?;
        replace(project, &self.0, false)
    }
    fn revert(&mut self, project: &mut Project) -> Result<(), CommandError> {
        replace(project, &self.0, true)
    }
}
fn replace(project: &mut Project, edit: &TerrainEdit, undo: bool) -> Result<(), CommandError> {
    let layer = project
        .layer_mut(edit.layer)
        .ok_or(CommandError::LayerNotFound(edit.layer))?;
    let LayerKind::Terrain { document } = &mut layer.kind else {
        return Err(CommandError::Other("layer is not terrain".into()));
    };
    let (expected, replacement) = if undo {
        (&edit.replacement, &edit.expected)
    } else {
        (&edit.expected, &edit.replacement)
    };
    if document != expected {
        return Err(CommandError::Other(
            "terrain changed since the edit began".into(),
        ));
    }
    *document = replacement.clone();
    Ok(())
}

#[derive(Debug)]
pub struct SetTerrainPreset {
    pub name: String,
    pub expected: Option<TerrainPreset>,
    pub replacement: Option<TerrainPreset>,
}
impl SetTerrainPreset {
    fn set(&self, project: &mut Project, undo: bool) -> Result<(), CommandError> {
        let (expected, replacement) = if undo {
            (&self.replacement, &self.expected)
        } else {
            (&self.expected, &self.replacement)
        };
        if project.terrain_presets.get(&self.name) != expected.as_ref() {
            return Err(CommandError::Other(
                "terrain preset changed since editing began".into(),
            ));
        }
        let mut candidate = project.clone();
        if let Some(value) = replacement {
            candidate
                .terrain_presets
                .insert(self.name.clone(), value.clone());
        } else {
            candidate.terrain_presets.remove(&self.name);
        }
        candidate
            .validate_terrain_storage()
            .map_err(CommandError::Other)?;
        project.terrain_presets = candidate.terrain_presets;
        Ok(())
    }
}
impl Command for SetTerrainPreset {
    fn changes(&self) -> ChangeSet {
        ChangeSet::document(ChangeFacet::Document)
    }
    fn label(&self) -> String {
        if self.replacement.is_some() {
            "Save terrain preset"
        } else {
            "Remove terrain preset"
        }
        .into()
    }
    fn apply(&mut self, project: &mut Project) -> Result<(), CommandError> {
        self.set(project, false)
    }
    fn revert(&mut self, project: &mut Project) -> Result<(), CommandError> {
        self.set(project, true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Layer, RasterSource,
        command::History,
        terrain::{LegacyTerrainNode, LegacyTerrainPipeline, TerrainDocument},
    };
    fn document(azimuth: f64) -> TerrainDocument {
        TerrainDocument::from_legacy(
            RasterSource::File {
                path: "dem.tif".into(),
                managed: None,
            },
            LegacyTerrainPipeline {
                nodes: vec![LegacyTerrainNode::Hillshade {
                    azimuth_deg: azimuth,
                    altitude_deg: 45.,
                    z_factor: 1.,
                }],
            },
        )
    }
    #[test]
    fn exact_terrain_edit_history_restores_ids_and_rejects_stale_or_invalid_replacement() {
        let expected = document(315.);
        let replacement = document(270.);
        let layer = Layer::new(
            "terrain",
            LayerKind::Terrain {
                document: expected.clone(),
            },
        );
        let id = layer.id;
        let mut project = Project::new("commands");
        project.layers.push(layer);
        let original = project.clone();
        let mut h = History::new();
        h.execute(
            &mut project,
            Box::new(ApplyTerrainEdit(TerrainEdit {
                layer: id,
                expected: expected.clone(),
                replacement: replacement.clone(),
            })),
        )
        .unwrap();
        // A terrain edit changes that layer's terrain facet only (#496).
        let committed = h.take_committed();
        assert_eq!(committed.len(), 1);
        assert_eq!(
            committed[0].changes,
            ChangeSet::layer(id, ChangeFacet::Terrain)
        );
        assert_eq!(h.layer_revision(id), 1);
        let applied = project.clone();
        h.undo(&mut project).unwrap();
        assert_eq!(
            Project {
                revision: 0,
                ..project.clone()
            },
            Project {
                revision: 0,
                ..original.clone()
            }
        );
        h.redo(&mut project).unwrap();
        assert_eq!(
            Project {
                revision: 0,
                ..project.clone()
            },
            Project {
                revision: 0,
                ..applied.clone()
            }
        );
        let before = project.clone();
        assert!(
            h.execute(
                &mut project,
                Box::new(ApplyTerrainEdit(TerrainEdit {
                    layer: id,
                    expected,
                    replacement: replacement.clone()
                }))
            )
            .is_err()
        );
        assert_eq!(project, before);
        let mut invalid = replacement.clone();
        invalid.version = 999;
        assert!(
            h.execute(
                &mut project,
                Box::new(ApplyTerrainEdit(TerrainEdit {
                    layer: id,
                    expected: replacement,
                    replacement: invalid
                }))
            )
            .is_err()
        );
        assert_eq!(project, before);
    }
    #[test]
    fn project_v1_v2_migration_empty_presets_and_future_mixed_payload_rejection() {
        for version in [1, 2] {
            let mut old = serde_json::to_value(Project::new("old")).unwrap();
            old["schema_version"] = version.into();
            old.as_object_mut().unwrap().remove("terrain_presets");
            for key in ["document_id", "revision", "pages"] {
                old.as_object_mut().unwrap().remove(key);
            }
            let migrated: Project = serde_json::from_value(old.clone()).unwrap();
            assert_eq!(migrated.schema_version, crate::project::BASE_SCHEMA_VERSION);
            assert!(migrated.terrain_presets.is_empty());
            old["terrain_presets"] = serde_json::json!({});
            assert!(serde_json::from_value::<Project>(old).is_err());
        }
        let mut future = serde_json::to_value(Project::new("future")).unwrap();
        future["schema_version"] = (crate::project::SCHEMA_VERSION + 1).into();
        assert!(serde_json::from_value::<Project>(future).is_err());
    }
}
