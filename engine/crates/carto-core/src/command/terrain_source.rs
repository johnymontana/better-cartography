//! Replace, relink or materialise the DEM of a terrain layer (#318): the
//! terrain document's sources and managed files and the layer's source
//! record, as one Undo step.
use super::{ChangeFacet, ChangeSet, Command, CommandError, SetLayerProvenance, WriteTarget};
use crate::project::{LayerId, LayerKind};
use crate::terrain::TerrainDocument;
use crate::{LayerSource, Project};

/// What a [`SetTerrainSource`] does, for its Undo label.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerrainSourceChangeKind {
    /// `terrain.source.set`: a new DEM.
    Replace,
    /// `terrain.source_link.set` to a linked file.
    Relink,
    /// `terrain.source_link.set` to a managed copy.
    Materialise,
    /// `terrain.offline.run`: a remote DEM copied into the map.
    Offline,
}

impl TerrainSourceChangeKind {
    /// The Undo label for layer `name`.
    pub fn label(self, name: &str) -> String {
        match self {
            TerrainSourceChangeKind::Replace => format!("Replace DEM of “{name}”"),
            TerrainSourceChangeKind::Relink => format!("Relink DEM of “{name}”"),
            TerrainSourceChangeKind::Materialise => format!("Copy DEM of “{name}” into map"),
            TerrainSourceChangeKind::Offline => format!("Prepare “{name}” Offline"),
        }
    }
}

/// Swap terrain layer `layer`'s document from `expected` to `replacement`
/// and its source record from `old` to `new`. The caller builds
/// `replacement` from `expected` by changing only `sources` and
/// `managed_files`, so the pipeline, processing grid, preprocessing and map
/// scale carry over. Apply refuses a layer whose document is no longer
/// `expected` (same guard as [`super::ApplyTerrainEdit`]) or whose record is
/// no longer `old` (the [`SetLayerProvenance`] guard), leaving it unchanged.
#[derive(Debug)]
pub struct SetTerrainSource {
    pub layer: LayerId,
    pub kind: TerrainSourceChangeKind,
    pub expected: TerrainDocument,
    pub replacement: TerrainDocument,
    provenance: SetLayerProvenance,
    /// The layer's name, for the Undo label, once applied.
    name: Option<String>,
}

impl SetTerrainSource {
    pub fn new(
        layer: LayerId,
        kind: TerrainSourceChangeKind,
        expected: TerrainDocument,
        replacement: TerrainDocument,
        old: Option<LayerSource>,
        new: Option<LayerSource>,
    ) -> Self {
        SetTerrainSource {
            layer,
            kind,
            expected,
            replacement,
            provenance: SetLayerProvenance { layer, old, new },
            name: None,
        }
    }

    /// The source record this command writes.
    pub fn source(&self) -> Option<&LayerSource> {
        self.provenance.new.as_ref()
    }

    fn document_of(
        project: &mut Project,
        layer: LayerId,
    ) -> Result<(&mut TerrainDocument, String), CommandError> {
        let found = project
            .layer_mut(layer)
            .ok_or(CommandError::LayerNotFound(layer))?;
        let name = found.name.clone();
        match &mut found.kind {
            LayerKind::Terrain { document } => Ok((document, name)),
            _ => Err(CommandError::Other("layer is not terrain".into())),
        }
    }
}

impl Command for SetTerrainSource {
    fn write_targets(&self) -> Vec<WriteTarget> {
        vec![
            WriteTarget {
                layer_id: Some(self.layer),
                path: "/terrain".into(),
            },
            WriteTarget {
                layer_id: Some(self.layer),
                path: "/provenance".into(),
            },
        ]
    }

    fn changes(&self) -> ChangeSet {
        let mut set = ChangeSet::layer(self.layer, ChangeFacet::Terrain);
        set.add_layer(self.layer, ChangeFacet::Tree);
        set
    }

    fn label(&self) -> String {
        self.kind.label(self.name.as_deref().unwrap_or("terrain"))
    }

    fn apply(&mut self, project: &mut Project) -> Result<(), CommandError> {
        // Every refusal comes before the first write.
        let (document, name) = Self::document_of(project, self.layer)?;
        if *document != self.expected {
            return Err(CommandError::Other(
                "terrain changed since the edit began".into(),
            ));
        }
        self.replacement.validate_storage().map_err(|e| {
            CommandError::Other(
                e.into_iter()
                    .map(|e| e.to_string())
                    .collect::<Vec<_>>()
                    .join("; "),
            )
        })?;
        self.provenance.apply(project)?;
        let (document, _) = Self::document_of(project, self.layer)?;
        *document = self.replacement.clone();
        self.name = Some(name);
        Ok(())
    }

    fn revert(&mut self, project: &mut Project) -> Result<(), CommandError> {
        let (document, _) = Self::document_of(project, self.layer)?;
        if *document != self.replacement {
            return Err(CommandError::Other(
                "terrain changed since the edit began".into(),
            ));
        }
        *document = self.expected.clone();
        self.provenance.revert(project)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command::History;
    use crate::project::Layer;
    use crate::terrain::{LegacyTerrainNode, LegacyTerrainPipeline};
    use crate::{RasterSource, VectorSource};

    fn document(path: &str) -> TerrainDocument {
        TerrainDocument::from_legacy(
            RasterSource::File {
                path: path.into(),
                managed: None,
            },
            LegacyTerrainPipeline {
                nodes: vec![LegacyTerrainNode::Hillshade {
                    azimuth_deg: 315.,
                    altitude_deg: 45.,
                    z_factor: 1.,
                }],
            },
        )
    }

    fn catalog(id: &str) -> Option<LayerSource> {
        Some(LayerSource::Catalog {
            snapshot: serde_json::json!({ "plan_id": id }),
        })
    }

    fn terrain_project() -> (Project, LayerId) {
        let mut project = Project::new("terrain");
        let mut layer = Layer::new(
            "Alps",
            LayerKind::Terrain {
                document: document("old.tif"),
            },
        );
        layer.source = catalog("old");
        let id = layer.id;
        project.layers.push(layer);
        (project, id)
    }

    fn state(project: &Project, id: LayerId) -> (TerrainDocument, Option<LayerSource>) {
        let layer = project.layer(id).unwrap();
        let LayerKind::Terrain { document } = &layer.kind else {
            panic!("terrain")
        };
        (document.clone(), layer.source.clone())
    }

    #[test]
    fn terrain_source_applies_undoes_and_redoes_document_and_record() {
        let (mut project, id) = terrain_project();
        let before = state(&project, id);
        let mut history = History::default();
        history
            .execute(
                &mut project,
                Box::new(SetTerrainSource::new(
                    id,
                    TerrainSourceChangeKind::Replace,
                    document("old.tif"),
                    document("new.tif"),
                    catalog("old"),
                    None,
                )),
            )
            .unwrap();
        assert_eq!(history.undo_label(), Some("Replace DEM of “Alps”"));
        let after = (document("new.tif"), None);
        assert_eq!(state(&project, id), after);
        history.undo(&mut project).unwrap();
        assert_eq!(state(&project, id), before);
        history.redo(&mut project).unwrap();
        assert_eq!(state(&project, id), after);
        let command = SetTerrainSource::new(
            id,
            TerrainSourceChangeKind::Offline,
            document("a"),
            document("b"),
            None,
            None,
        );
        assert_eq!(
            command.changes().layers[&id],
            [ChangeFacet::Terrain, ChangeFacet::Tree]
                .into_iter()
                .collect()
        );
        let paths: Vec<_> = command
            .write_targets()
            .into_iter()
            .map(|t| t.path)
            .collect();
        assert_eq!(paths, ["/terrain", "/provenance"]);
    }

    #[test]
    fn terrain_source_labels_name_the_operation() {
        let (mut project, id) = terrain_project();
        for (kind, label) in [
            (TerrainSourceChangeKind::Relink, "Relink DEM of “Alps”"),
            (
                TerrainSourceChangeKind::Materialise,
                "Copy DEM of “Alps” into map",
            ),
            (TerrainSourceChangeKind::Offline, "Prepare “Alps” Offline"),
        ] {
            let mut command = SetTerrainSource::new(
                id,
                kind,
                document("old.tif"),
                document("old.tif"),
                catalog("old"),
                catalog("old"),
            );
            command.apply(&mut project).unwrap();
            assert_eq!(command.label(), label);
            command.revert(&mut project).unwrap();
        }
    }

    #[test]
    fn terrain_source_refuses_a_stale_document() {
        let (mut project, id) = terrain_project();
        let before = serde_json::to_string(&project).unwrap();
        let mut stale = SetTerrainSource::new(
            id,
            TerrainSourceChangeKind::Replace,
            document("elsewhere.tif"),
            document("new.tif"),
            catalog("old"),
            None,
        );
        let error = stale.apply(&mut project).unwrap_err();
        assert!(error.to_string().contains("terrain changed"), "{error}");
        assert_eq!(serde_json::to_string(&project).unwrap(), before);
    }

    #[test]
    fn terrain_source_refuses_a_stale_record() {
        let (mut project, id) = terrain_project();
        let before = serde_json::to_string(&project).unwrap();
        let mut stale = SetTerrainSource::new(
            id,
            TerrainSourceChangeKind::Replace,
            document("old.tif"),
            document("new.tif"),
            catalog("elsewhere"),
            None,
        );
        let error = stale.apply(&mut project).unwrap_err();
        assert!(
            error.to_string().contains("the layer's source changed"),
            "{error}"
        );
        assert_eq!(serde_json::to_string(&project).unwrap(), before);
    }

    #[test]
    fn terrain_source_refuses_a_layer_that_is_not_terrain() {
        let mut project = Project::new("terrain");
        let layer = Layer::vector(
            "Places",
            VectorSource::Table {
                table: "places".into(),
                geometry_column: "geom".into(),
                crs: crate::Crs::WGS84,
                derived: None,
            },
            crate::style::VectorStyle::default(),
        );
        let id = layer.id;
        project.layers.push(layer);
        let before = serde_json::to_string(&project).unwrap();
        let mut command = SetTerrainSource::new(
            id,
            TerrainSourceChangeKind::Replace,
            document("old.tif"),
            document("new.tif"),
            None,
            None,
        );
        assert!(command.apply(&mut project).is_err());
        assert_eq!(serde_json::to_string(&project).unwrap(), before);
        let mut missing = SetTerrainSource::new(
            LayerId::new(),
            TerrainSourceChangeKind::Replace,
            document("old.tif"),
            document("new.tif"),
            None,
            None,
        );
        assert!(matches!(
            missing.apply(&mut project),
            Err(CommandError::LayerNotFound(_))
        ));
    }
}
