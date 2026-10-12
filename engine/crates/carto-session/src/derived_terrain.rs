//! Shared contour authoring: immutable input capture, worker preparation, then
//! one short publication Command. Style/view edits remain current throughout.
use std::collections::BTreeSet;
use std::fmt;

use carto_core::command::{Command, CommandError};
pub use carto_core::derived_terrain::{
    ContourSettings, ContourSimplification, ContourUnit, DerivedTerrainInput,
    DerivedTerrainProduct, DerivedTerrainVector,
};
pub use carto_core::terrain::GridWindow;
use carto_core::{Layer, LayerId, LayerKind, Project, VectorSource, VectorStyle};
use carto_data::terrain::{NativeElevationProvider, TerrainResolver, reopen_elevation_sources};
use carto_data::{
    Database,
    derived_vector::{self, ContourLimits, PreparedDerivedVector},
};
use carto_terrain::TerrainReadControl;
use serde::{Deserialize, Serialize};

use crate::terrain::TerrainJobLease;
use crate::{DataVersion, LayerSummary, Session, SessionError, TerrainAssetStore};
fn error(s: impl Into<String>) -> SessionError {
    SessionError::Other(s.into())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContourSpec {
    pub source: LayerId,
    /// None means the complete processing grid, never the canvas viewport.
    pub aoi: Option<GridWindow>,
    pub settings: ContourSettings,
    pub parent: Option<LayerId>,
    /// Refresh an existing generated layer, retaining its current style/name.
    pub replace: Option<LayerId>,
}

pub struct ContourSnapshot {
    job: TerrainJobLease,
    spec: ContourSpec,
    input: DerivedTerrainInput,
    aoi: GridWindow,
    destination: Vec<LayerId>,
    old_source: Option<VectorSource>,
    database: Option<Database>,
    version: Option<DataVersion>,
    assets: TerrainAssetStore,
}
pub struct PreparedContours {
    snapshot: ContourSnapshot,
    generation: PreparedDerivedVector,
    database_for_session: Option<Database>,
}
impl PreparedContours {
    pub fn descriptor(&self) -> &DerivedTerrainVector {
        self.generation.descriptor()
    }
}
impl ContourSnapshot {
    pub fn prepare(self) -> Result<PreparedContours, SessionError> {
        self.prepare_with_limits(ContourLimits::default())
    }
    pub fn prepare_with_limits(
        mut self,
        limits: ContourLimits,
    ) -> Result<PreparedContours, SessionError> {
        self.job.check()?;
        let materialized = self
            .assets
            .materialize(&self.input.managed_files, &self.job.control)?;
        let root = materialized.root()?;
        let resolver = TerrainResolver {
            package_dir: Some(root.path().to_path_buf()),
            ..Default::default()
        };
        let sources = reopen_elevation_sources(
            &self.input.sources,
            &self.input.grid,
            &self.input.preprocessing,
            &resolver,
            &self.job.control,
        )?;
        let mut provider = NativeElevationProvider::open(&sources, &self.job.control)?;
        let database = self
            .database
            .take()
            .map(Ok)
            .unwrap_or_else(Database::open_in_memory)?;
        let table = format!(
            "{}{}",
            derived_vector::GENERATION_TABLE_PREFIX,
            LayerId::new().to_string().replace('-', "")
        );
        let generation = derived_vector::prepare_contours(
            database,
            table,
            self.input.clone(),
            self.aoi,
            self.spec.settings.clone(),
            &mut provider,
            &self.job.control,
            limits,
        )?;
        let database_for_session = if self.version.is_none() {
            Some(generation.database_clone()?)
        } else {
            None
        };
        self.job.check()?;
        Ok(PreparedContours {
            snapshot: self,
            generation,
            database_for_session,
        })
    }
}

fn physical_input(project: &Project, id: LayerId) -> Result<DerivedTerrainInput, SessionError> {
    let layer = project
        .layer(id)
        .ok_or_else(|| error("terrain source layer no longer exists"))?;
    match &layer.kind {
        LayerKind::Terrain { document } => {
            let processing = document
                .processing
                .as_ref()
                .ok_or_else(|| error("terrain processing grid is unresolved"))?;
            let mut preprocessing = document
                .preprocessing
                .clone()
                .ok_or_else(|| error("terrain preprocessing is unresolved"))?;
            // Contours v1 deliberately use original physical support. An artistic
            // pipeline or configured shade/void-fill is never an implicit input.
            preprocessing.void_fill = None;
            Ok(DerivedTerrainInput {
                source_layer: id,
                sources: document.sources.clone(),
                grid: processing.grid.clone(),
                preprocessing,
                managed_files: document.managed_files.clone(),
            })
        }
        LayerKind::Vector {
            source:
                VectorSource::Table {
                    derived: Some(derived),
                    ..
                },
            ..
        } => Ok(derived.input.clone()),
        _ => Err(error(
            "select a prepared terrain or generated contour layer",
        )),
    }
}
impl Session {
    /// Generation tables are immutable because history and prepared exports can
    /// reference the same generation. Style, filter and label edits remain normal.
    pub(crate) fn require_mutable_vector_data(&self, id: &str) -> Result<(), SessionError> {
        self.require_imported_attributes(id)?;
        let layer = self
            .project
            .layer(Self::parse_id(id)?)
            .ok_or_else(|| error("layer does not exist"))?;
        if matches!(
            &layer.kind,
            LayerKind::Vector {
                source: VectorSource::Table {
                    table,
                    derived,
                    ..
                },
                ..
            } if derived.is_some() || derived_vector::is_generation_table(table)
        ) {
            return Err(error(
                "generated contour data is immutable; regenerate it to change its attributes or geometry",
            ));
        }
        Ok(())
    }
    pub fn snapshot_contours(
        &self,
        spec: ContourSpec,
        control: TerrainReadControl,
    ) -> Result<ContourSnapshot, SessionError> {
        let job = self.terrain_job(control)?;
        self.check_unlocked(spec.source)?;
        let input = physical_input(&self.project, spec.source)?;
        input.validate().map_err(error)?;
        spec.settings.validate().map_err(error)?;
        let aoi = match spec.aoi {
            Some(aoi) => aoi,
            None => GridWindow {
                x: 0,
                y: 0,
                width: u32::try_from(input.grid.width)
                    .map_err(|_| error("choose a contour AOI narrower than 2³² samples"))?,
                height: u32::try_from(input.grid.height)
                    .map_err(|_| error("choose a contour AOI shorter than 2³² samples"))?,
            },
        };
        carto_core::derived_terrain::validate_aoi(&input.grid, aoi).map_err(error)?;
        let destination = self.terrain_destination(spec.parent)?;
        let old_source = if let Some(target) = spec.replace {
            self.check_unlocked(target)?;
            let layer = self
                .project
                .layer(target)
                .ok_or_else(|| error("contour replacement layer does not exist"))?;
            let LayerKind::Vector {
                source:
                    source @ VectorSource::Table {
                        derived: Some(_), ..
                    },
                ..
            } = &layer.kind
            else {
                return Err(error("only generated vectors can be regenerated"));
            };
            Some(source.clone())
        } else {
            None
        };
        self.terrain_assets.require(&input.managed_files)?;
        let database = self.db.as_ref().map(Database::try_clone).transpose()?;
        let version = database.as_ref().map(|db| DataVersion {
            database_id: db.id(),
            revision: self.data_revision,
        });
        Ok(ContourSnapshot {
            job,
            spec,
            input,
            aoi,
            destination,
            old_source,
            database,
            version,
            assets: self.terrain_assets.clone(),
        })
    }
    pub fn commit_contours(
        &mut self,
        mut prepared: PreparedContours,
        name: &str,
    ) -> Result<LayerSummary, SessionError> {
        let capture = &prepared.snapshot;
        capture.job.check_session(self)?;
        let current = self.db.as_ref().map(|db| DataVersion {
            database_id: db.id(),
            revision: self.data_revision,
        });
        if current != capture.version {
            return Err(error(
                "Map data changed during contour generation; try again",
            ));
        }
        self.check_unlocked(capture.spec.source)?;
        if physical_input(&self.project, capture.spec.source)? != capture.input {
            return Err(error(
                "Terrain source changed during contour generation; try again",
            ));
        }
        if self.terrain_destination(capture.spec.parent)? != capture.destination {
            return Err(error("Contour destination changed during generation"));
        }
        self.terrain_assets.require(&capture.input.managed_files)?;
        prepared.generation.descriptor().validate().map_err(error)?;
        let new_source = VectorSource::Table {
            table: prepared.generation.table().into(),
            geometry_column: "geom".into(),
            crs: capture.input.grid.crs.clone(),
            derived: Some(Box::new(prepared.generation.descriptor().clone())),
        };
        let id;
        let new_layer;
        if let Some(target) = capture.spec.replace {
            self.check_unlocked(target)?;
            let layer = self
                .project
                .layer(target)
                .ok_or_else(|| error("Contour replacement layer disappeared"))?;
            let LayerKind::Vector {
                source,
                label_overrides,
                ..
            } = &layer.kind
            else {
                return Err(error("Contour replacement is no longer a vector"));
            };
            if Some(source) != capture.old_source.as_ref() {
                return Err(error(
                    "Contour generation changed while preparing its replacement",
                ));
            }
            let VectorSource::Table {
                derived: Some(previous),
                ..
            } = source
            else {
                return Err(error("Contour replacement lost its lineage"));
            };
            let next = prepared.generation.descriptor();
            if previous.fingerprint == next.fingerprint
                && previous.content_revision != next.content_revision
            {
                return Err(error(
                    "Identical contour input produced different output; regeneration was not applied",
                ));
            }
            if !label_overrides.is_empty() && previous.fingerprint != next.fingerprint {
                return Err(error(
                    "Contour geometry/settings changed with manual label overrides; review the existing feature keys and geometry signatures before regenerating",
                ));
            }
            id = target;
            new_layer = None;
        } else {
            if name.trim().is_empty() || name.chars().any(char::is_control) {
                return Err(error("contour layer needs a name"));
            }
            let layer = Layer::vector(name, new_source.clone(), contour_style()?);
            id = layer.id;
            new_layer = Some(layer);
        }
        // Everything after this preflight is the single Command's model/COMMIT
        // transition. New empty sessions adopt their already-cloned DB only
        // after success; failure leaves the original model/DB/history unchanged.
        let command = PublishContours {
            generation: Some(prepared.generation),
            id,
            parent: capture.spec.parent,
            layer: new_layer,
            old_source: capture.old_source.clone(),
            new_source,
            _assets: capture.assets.clone(),
        };
        self.history.execute(&mut self.project, Box::new(command))?;
        if let Some(database) = prepared.database_for_session.take() {
            self.db = Some(database);
        }
        self.after_history();
        self.layer_summary(id)
    }
}

fn contour_style() -> Result<VectorStyle, SessionError> {
    VectorStyle::from_json(r##"{"rules":[{"name":"Index contours","filter":"is_index","symbol":{"layers":[{"type":"stroke","color":"#795d45","width":0.8}]}},{"name":"Intermediate contours","filter":"NOT is_index","symbol":{"layers":[{"type":"stroke","color":"#94765c","width":0.35}]}}]}"##).map_err(|e|error(e.to_string()))
}
struct PublishContours {
    generation: Option<PreparedDerivedVector>,
    id: LayerId,
    parent: Option<LayerId>,
    layer: Option<Layer>,
    old_source: Option<VectorSource>,
    new_source: VectorSource,
    _assets: TerrainAssetStore,
}
impl fmt::Debug for PublishContours {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PublishContours")
            .field("id", &self.id)
            .finish()
    }
}
impl Command for PublishContours {
    fn label(&self) -> String {
        if self.old_source.is_some() {
            "Regenerate contours"
        } else {
            "Generate contours"
        }
        .into()
    }
    fn touches_data(&self) -> bool {
        true
    }
    fn apply(&mut self, project: &mut Project) -> Result<(), CommandError> {
        if let Some(expected) = &self.old_source {
            let layer = project
                .layer(self.id)
                .ok_or(CommandError::LayerNotFound(self.id))?;
            if !matches!(&layer.kind,LayerKind::Vector{source,..} if source==expected) {
                return Err(CommandError::Other(
                    "contour source changed before publication".into(),
                ));
            }
        } else if project.layer(self.id).is_some() || project.children_of(self.parent).is_none() {
            return Err(CommandError::Other(
                "contour destination changed before publication".into(),
            ));
        }
        if let Some(prepared) = &mut self.generation {
            prepared
                .commit()
                .map_err(|e| CommandError::Other(e.to_string()))?;
        }
        if self.old_source.is_some() {
            let Some(Layer {
                kind: LayerKind::Vector { source, .. },
                ..
            }) = project.layer_mut(self.id)
            else {
                return Err(CommandError::LayerNotFound(self.id));
            };
            *source = self.new_source.clone();
        } else {
            project
                .attach(
                    self.parent,
                    usize::MAX,
                    self.layer.as_ref().expect("new layer").clone(),
                )
                .map_err(|_| CommandError::Other("contour destination disappeared".into()))?;
        }
        if let Some(mut prepared) = self.generation.take() {
            prepared.accept_publication();
        }
        Ok(())
    }
    fn revert(&mut self, project: &mut Project) -> Result<(), CommandError> {
        if let Some(previous) = &self.old_source {
            let Some(Layer {
                kind: LayerKind::Vector { source, .. },
                ..
            }) = project.layer_mut(self.id)
            else {
                return Err(CommandError::LayerNotFound(self.id));
            };
            if *source != self.new_source {
                return Err(CommandError::Other(
                    "contour source changed before Undo".into(),
                ));
            }
            *source = previous.clone();
        } else {
            self.layer = Some(
                project
                    .detach(self.id)
                    .ok_or(CommandError::LayerNotFound(self.id))?,
            );
        }
        Ok(())
    }
}

pub(crate) fn referenced_generation_tables(project: &Project) -> BTreeSet<String> {
    fn visit(layers: &[Layer], tables: &mut BTreeSet<String>) {
        for layer in layers {
            match &layer.kind {
                LayerKind::Vector {
                    source: VectorSource::Table { table, .. },
                    ..
                } if derived_vector::is_generation_table(table) => {
                    tables.insert(table.to_ascii_lowercase());
                }
                LayerKind::Group { children } => visit(children, tables),
                _ => {}
            }
        }
    }
    let mut tables = BTreeSet::new();
    visit(&project.layers, &mut tables);
    tables
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContourSourceInfo {
    pub width: u64,
    pub height: u64,
    pub generated: bool,
    pub settings: ContourSettings,
    pub aoi: Option<GridWindow>,
}
impl Session {
    pub fn contour_source_info(&self, id: &str) -> Result<ContourSourceInfo, SessionError> {
        let id: LayerId = id.parse().map_err(|_| error("invalid terrain layer ID"))?;
        let input = physical_input(&self.project, id)?;
        let prior = self.project.layer(id).and_then(|layer| match &layer.kind {
            LayerKind::Vector {
                source:
                    VectorSource::Table {
                        derived: Some(derived),
                        ..
                    },
                ..
            } => Some(derived),
            _ => None,
        });
        let settings = prior
            .map(|d| match &d.product {
                DerivedTerrainProduct::Contours(s) => s.clone(),
            })
            .unwrap_or_default();
        Ok(ContourSourceInfo {
            width: input.grid.width,
            height: input.grid.height,
            generated: prior.is_some(),
            settings,
            aoi: prior.map(|d| d.aoi),
        })
    }
}

#[cfg(test)]
mod tests;
