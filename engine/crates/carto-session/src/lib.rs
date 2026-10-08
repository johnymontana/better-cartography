//! A session is one open project: the [`Project`] model, its undo
//! [`History`], the project [`Database`] and rendering. The UniFFI layer and
//! the CLI are both thin wrappers over it, so every capability exists once.

use std::path::{Path, PathBuf};

use carto_core::command::{
    AddLayer, CommandError, History, RemoveLayer, SetLayerVisibility, SetView,
};
use carto_core::package::{self, Manifest, PackageError};
use carto_core::{Color, Crs, Layer, LayerId, LayerKind, Project, VectorSource, VectorStyle, View};
use carto_data::{DataError, Database, sanitize_table_name};
use carto_render::{RenderError, Viewport, build_scene, render_png};
use serde::{Deserialize, Serialize};

pub use carto_core::Bbox;

#[derive(Debug, thiserror::Error)]
pub enum SessionError {
    #[error(transparent)]
    Package(#[from] PackageError),
    #[error(transparent)]
    Data(#[from] DataError),
    #[error(transparent)]
    Render(#[from] RenderError),
    #[error(transparent)]
    Command(#[from] CommandError),
    #[error("invalid project JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("the project has no database yet")]
    NoDatabase,
    #[error("layer not found: {0}")]
    LayerNotFound(String),
    #[error("{0}")]
    Other(String),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LayerSummary {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub visible: bool,
    pub depth: u32,
}

pub struct Session {
    project: Project,
    history: History,
    db: Option<Database>,
    package_dir: Option<PathBuf>,
}

impl Session {
    pub fn new(name: impl Into<String>) -> Self {
        Session {
            project: Project::new(name),
            history: History::new(),
            db: None,
            package_dir: None,
        }
    }

    /// Change the map CRS. Layers are reprojected on the fly, so this is cheap.
    pub fn set_crs(&mut self, crs: Crs) {
        self.project.crs = crs;
    }

    pub fn open_package(dir: &Path) -> Result<Self, SessionError> {
        let project = package::load(dir)?;
        let db_path = package::database_path(dir);
        let db = if db_path.exists() {
            Some(Database::open(&db_path)?)
        } else {
            None
        };
        Ok(Session {
            project,
            history: History::new(),
            db,
            package_dir: Some(dir.to_path_buf()),
        })
    }

    /// Save into a package directory, creating it if needed. The database is
    /// copied into the package on first save and on Save As.
    pub fn save_package(&mut self, dir: &Path) -> Result<Manifest, SessionError> {
        let manifest = package::save(&self.project, dir)?;
        let db_path = package::database_path(dir);
        let needs_copy = self.package_dir.as_deref() != Some(dir) || !db_path.exists();
        if needs_copy && let Some(db) = &self.db {
            if db_path.exists() {
                std::fs::remove_file(&db_path).map_err(|e| SessionError::Other(e.to_string()))?;
            }
            db.copy_to_file(&db_path)?;
            self.db = Some(Database::open(&db_path)?);
        }
        self.package_dir = Some(dir.to_path_buf());
        Ok(manifest)
    }

    pub fn project(&self) -> &Project {
        &self.project
    }

    pub fn package_dir(&self) -> Option<&Path> {
        self.package_dir.as_deref()
    }

    pub fn project_json(&self) -> Result<String, SessionError> {
        Ok(self.project.to_json()?)
    }

    pub fn manifest_json(&self) -> Result<String, SessionError> {
        Ok(Manifest::new().to_json()?)
    }

    /// Replace the project model (used by the app's document loading). The
    /// undo history is cleared.
    pub fn load_project_json(&mut self, json: &str) -> Result<(), SessionError> {
        self.project = Project::from_json(json)?;
        self.history = History::new();
        Ok(())
    }

    /// Attach the package's database after the document knows where it lives.
    pub fn attach_database(&mut self, path: &Path) -> Result<(), SessionError> {
        self.db = Some(Database::open(path)?);
        Ok(())
    }

    pub fn database(&self) -> Option<&Database> {
        self.db.as_ref()
    }

    pub fn list_layers(&self) -> Vec<LayerSummary> {
        fn walk(layers: &[Layer], depth: u32, out: &mut Vec<LayerSummary>) {
            for l in layers {
                out.push(LayerSummary {
                    id: l.id.to_string(),
                    name: l.name.clone(),
                    kind: l.kind.type_name().to_string(),
                    visible: l.visible,
                    depth,
                });
                if let LayerKind::Group { children } = &l.kind {
                    walk(children, depth + 1, out);
                }
            }
        }
        let mut out = Vec::new();
        walk(&self.project.layers, 0, &mut out);
        out
    }

    fn parse_id(id: &str) -> Result<LayerId, SessionError> {
        id.parse()
            .map_err(|_| SessionError::LayerNotFound(id.to_string()))
    }

    /// Import a vector file into the project database and add a layer for
    /// it. The first layer added also sets the view to its extent.
    pub fn import_vector(
        &mut self,
        path: &Path,
        name: Option<&str>,
    ) -> Result<LayerSummary, SessionError> {
        let stem = path
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| "layer".into());
        let display_name = name.map(str::to_string).unwrap_or_else(|| stem.clone());
        let table = sanitize_table_name(&stem);

        if self.db.is_none() {
            self.db = Some(match &self.package_dir {
                Some(dir) => Database::open(&package::database_path(dir))?,
                None => Database::open_in_memory()?,
            });
        }
        let target_crs = self.project.crs.to_auth_string();
        let db = self.db.as_ref().expect("database was just created");
        let summary = db.import_vector(path, &table)?;
        let crs = summary
            .crs
            .as_deref()
            .map(Crs::parse_auth_string)
            .or_else(|| carto_data::vector_crs(path))
            .unwrap_or(Crs::WGS84);
        let geometry_column = summary.geometry_column.clone().ok_or_else(|| {
            SessionError::Other(format!("{} has no geometry column", path.display()))
        })?;
        let style = match summary
            .geometry_type
            .as_deref()
            .map(|t| t.to_ascii_uppercase())
        {
            Some(t) if t.contains("POLYGON") => VectorStyle::default_polygon(),
            Some(t) if t.contains("LINESTRING") => VectorStyle::default_line(),
            Some(t) if t.contains("POINT") => VectorStyle::default_point(),
            _ => VectorStyle::default_polygon(),
        };
        let extent =
            db.extent_transformed(&table, &geometry_column, &crs.to_auth_string(), &target_crs)?;

        let layer = Layer::vector(
            display_name,
            VectorSource::Table {
                table,
                geometry_column,
                crs,
            },
            style,
        );
        let id = layer.id;
        let is_first = self.project.layers.is_empty();
        self.history.begin(format!("Import “{}”", layer.name));
        self.history
            .execute(&mut self.project, Box::new(AddLayer { layer, index: None }))?;
        if is_first
            && let Some(ext) = extent
            && ext.is_valid()
        {
            let view = View {
                extent: ext.padded(0.05),
                ..self.project.view.clone()
            };
            self.history
                .execute(&mut self.project, Box::new(SetView::new(view)))?;
        }
        self.history.end();
        tracing::info!(table = %id, rows = summary.rows, "imported vector layer");

        self.list_layers()
            .into_iter()
            .find(|l| l.id == id.to_string())
            .ok_or_else(|| SessionError::LayerNotFound(id.to_string()))
    }

    pub fn set_layer_visibility(&mut self, id: &str, visible: bool) -> Result<(), SessionError> {
        let id = Self::parse_id(id)?;
        self.history.execute(
            &mut self.project,
            Box::new(SetLayerVisibility::new(id, visible)),
        )?;
        Ok(())
    }

    pub fn remove_layer(&mut self, id: &str) -> Result<(), SessionError> {
        let id = Self::parse_id(id)?;
        self.history
            .execute(&mut self.project, Box::new(RemoveLayer::new(id)))?;
        Ok(())
    }

    pub fn set_view_extent(&mut self, extent: Bbox) -> Result<(), SessionError> {
        let view = View {
            extent,
            ..self.project.view.clone()
        };
        self.history
            .execute(&mut self.project, Box::new(SetView::new(view)))?;
        Ok(())
    }

    pub fn view_extent(&self) -> Bbox {
        self.project.view.extent
    }

    /// Set the view to the union of every table-backed vector layer's extent.
    pub fn zoom_to_all(&mut self) -> Result<bool, SessionError> {
        let db = self.db.as_ref().ok_or(SessionError::NoDatabase)?;
        let target = self.project.crs.to_auth_string();
        let mut union: Option<Bbox> = None;
        fn walk<'a>(layers: &'a [Layer], out: &mut Vec<&'a Layer>) {
            for l in layers {
                match &l.kind {
                    LayerKind::Group { children } => walk(children, out),
                    _ => out.push(l),
                }
            }
        }
        let mut leaves = Vec::new();
        walk(&self.project.layers, &mut leaves);
        for layer in leaves {
            if let LayerKind::Vector {
                source:
                    VectorSource::Table {
                        table,
                        geometry_column,
                        crs,
                    },
                ..
            } = &layer.kind
                && let Some(ext) =
                    db.extent_transformed(table, geometry_column, &crs.to_auth_string(), &target)?
            {
                match &mut union {
                    Some(u) => u.expand_to_include(&ext),
                    None => union = Some(ext),
                }
            }
        }
        let Some(ext) = union.filter(Bbox::is_valid) else {
            return Ok(false);
        };
        self.set_view_extent(ext.padded(0.05))?;
        Ok(true)
    }

    /// Copy the project database to `path`. Returns `false` when the project
    /// has no database yet.
    pub fn export_database(&self, path: &Path) -> Result<bool, SessionError> {
        match &self.db {
            Some(db) => {
                if path.exists() {
                    std::fs::remove_file(path).map_err(|e| SessionError::Other(e.to_string()))?;
                }
                db.copy_to_file(path)?;
                Ok(true)
            }
            None => Ok(false),
        }
    }

    pub fn undo(&mut self) -> Result<Option<String>, SessionError> {
        Ok(self.history.undo(&mut self.project)?)
    }

    pub fn redo(&mut self) -> Result<Option<String>, SessionError> {
        Ok(self.history.redo(&mut self.project)?)
    }

    pub fn can_undo(&self) -> bool {
        self.history.can_undo()
    }

    pub fn can_redo(&self) -> bool {
        self.history.can_redo()
    }

    /// Render the current view to PNG at the given pixel size.
    pub fn render_png(&self, width: u32, height: u32) -> Result<Vec<u8>, SessionError> {
        let db = self.db.as_ref().ok_or(SessionError::NoDatabase)?;
        let vp = Viewport::fit(self.project.view.extent, width, height);
        let dl = build_scene(db, &self.project, &vp)?;
        Ok(render_png(&dl, width, height, Some(Color::WHITE))?)
    }
}
