//! Swift-facing engine API. Keep this thin: all behaviour lives in
//! `carto-session`; this crate only adapts types and errors.

use std::path::Path;
use std::sync::Mutex;

use carto_session::{Session, SessionError};

uniffi::setup_scaffolding!();

#[derive(Debug, thiserror::Error, uniffi::Error)]
#[uniffi(flat_error)]
pub enum EngineError {
    #[error("{0}")]
    Failed(String),
}

impl From<SessionError> for EngineError {
    fn from(e: SessionError) -> Self {
        EngineError::Failed(e.to_string())
    }
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct LayerSummary {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub visible: bool,
    pub depth: u32,
}

impl From<carto_session::LayerSummary> for LayerSummary {
    fn from(l: carto_session::LayerSummary) -> Self {
        LayerSummary {
            id: l.id,
            name: l.name,
            kind: l.kind,
            visible: l.visible,
            depth: l.depth,
        }
    }
}

/// Visible extent in map CRS units.
#[derive(Debug, Clone, Copy, uniffi::Record)]
pub struct ViewExtent {
    pub min_x: f64,
    pub min_y: f64,
    pub max_x: f64,
    pub max_y: f64,
}

impl From<carto_session::Bbox> for ViewExtent {
    fn from(b: carto_session::Bbox) -> Self {
        ViewExtent {
            min_x: b.min_x,
            min_y: b.min_y,
            max_x: b.max_x,
            max_y: b.max_y,
        }
    }
}

impl From<ViewExtent> for carto_session::Bbox {
    fn from(v: ViewExtent) -> Self {
        carto_session::Bbox::new(v.min_x, v.min_y, v.max_x, v.max_y)
    }
}

#[derive(uniffi::Object)]
pub struct Engine {
    session: Mutex<Session>,
}

impl Engine {
    fn with<T>(
        &self,
        f: impl FnOnce(&mut Session) -> Result<T, SessionError>,
    ) -> Result<T, EngineError> {
        let mut s = self
            .session
            .lock()
            .map_err(|_| EngineError::Failed("engine lock poisoned".into()))?;
        f(&mut s).map_err(Into::into)
    }
}

#[uniffi::export]
impl Engine {
    #[uniffi::constructor]
    pub fn new() -> std::sync::Arc<Self> {
        std::sync::Arc::new(Engine {
            session: Mutex::new(Session::new("Untitled Map")),
        })
    }

    pub fn version(&self) -> String {
        env!("CARGO_PKG_VERSION").to_string()
    }

    pub fn new_project(&self, name: String) {
        if let Ok(mut s) = self.session.lock() {
            *s = Session::new(name);
        }
    }

    pub fn open_package(&self, path: String) -> Result<(), EngineError> {
        let session = Session::open_package(Path::new(&path))?;
        if let Ok(mut s) = self.session.lock() {
            *s = session;
        }
        Ok(())
    }

    pub fn save_package(&self, path: String) -> Result<(), EngineError> {
        self.with(|s| s.save_package(Path::new(&path)).map(|_| ()))
    }

    pub fn project_json(&self) -> Result<String, EngineError> {
        self.with(|s| s.project_json())
    }

    pub fn manifest_json(&self) -> Result<String, EngineError> {
        self.with(|s| s.manifest_json())
    }

    pub fn load_project_json(&self, json: String) -> Result<(), EngineError> {
        self.with(|s| s.load_project_json(&json))
    }

    pub fn attach_database(&self, path: String) -> Result<(), EngineError> {
        self.with(|s| s.attach_database(Path::new(&path)))
    }

    pub fn list_layers(&self) -> Vec<LayerSummary> {
        self.session
            .lock()
            .map(|s| s.list_layers().into_iter().map(Into::into).collect())
            .unwrap_or_default()
    }

    pub fn import_vector(
        &self,
        path: String,
        name: Option<String>,
    ) -> Result<LayerSummary, EngineError> {
        self.with(|s| {
            s.import_vector(Path::new(&path), name.as_deref())
                .map(Into::into)
        })
    }

    pub fn set_layer_visibility(&self, id: String, visible: bool) -> Result<(), EngineError> {
        self.with(|s| s.set_layer_visibility(&id, visible))
    }

    pub fn remove_layer(&self, id: String) -> Result<(), EngineError> {
        self.with(|s| s.remove_layer(&id))
    }

    pub fn view_extent(&self) -> ViewExtent {
        self.session
            .lock()
            .map(|s| s.view_extent().into())
            .unwrap_or(ViewExtent {
                min_x: 0.0,
                min_y: 0.0,
                max_x: 1.0,
                max_y: 1.0,
            })
    }

    pub fn set_view_extent(&self, extent: ViewExtent) -> Result<(), EngineError> {
        self.with(|s| s.set_view_extent(extent.into()))
    }

    pub fn zoom_to_all(&self) -> Result<bool, EngineError> {
        self.with(|s| s.zoom_to_all())
    }

    pub fn export_database(&self, path: String) -> Result<bool, EngineError> {
        self.with(|s| s.export_database(Path::new(&path)))
    }

    pub fn undo(&self) -> Result<Option<String>, EngineError> {
        self.with(|s| s.undo())
    }

    pub fn redo(&self) -> Result<Option<String>, EngineError> {
        self.with(|s| s.redo())
    }

    pub fn can_undo(&self) -> bool {
        self.session.lock().map(|s| s.can_undo()).unwrap_or(false)
    }

    pub fn can_redo(&self) -> bool {
        self.session.lock().map(|s| s.can_redo()).unwrap_or(false)
    }

    /// Render the current view to PNG. The Metal path replaces this for the
    /// interactive canvas; this stays for previews, Quick Look and the agent.
    pub fn render_png(&self, width: u32, height: u32) -> Result<Vec<u8>, EngineError> {
        self.with(|s| s.render_png(width, height))
    }
}
