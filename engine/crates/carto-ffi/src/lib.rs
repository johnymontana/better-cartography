//! Swift-facing engine API. Keep this thin: all behaviour lives in
//! `carto-session`; this crate only adapts types and errors.

use std::path::Path;
use std::sync::Mutex;

use carto_session::{MetalTarget, Session, SessionError};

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

/// An sRGB colour with straight alpha, 0–255 per channel. Stored in the
/// style JSON as `#rrggbb` or `#rrggbbaa`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct StyleColor {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl From<carto_session::Color> for StyleColor {
    fn from(c: carto_session::Color) -> Self {
        StyleColor {
            r: c.r,
            g: c.g,
            b: c.b,
            a: c.a,
        }
    }
}

impl From<StyleColor> for carto_session::Color {
    fn from(c: StyleColor) -> Self {
        carto_session::Color::rgba(c.r, c.g, c.b, c.a)
    }
}

/// Fill colour, stroke colour and stroke width of a layer's first rule.
/// Read: `None` means the rule has no such property. Write: `None` leaves
/// it unchanged.
#[derive(Debug, Clone, Copy, PartialEq, uniffi::Record)]
pub struct SimpleStyle {
    pub fill: Option<StyleColor>,
    pub stroke: Option<StyleColor>,
    pub stroke_width: Option<f64>,
}

impl From<carto_session::SimpleStyle> for SimpleStyle {
    fn from(s: carto_session::SimpleStyle) -> Self {
        SimpleStyle {
            fill: s.fill.map(Into::into),
            stroke: s.stroke.map(Into::into),
            stroke_width: s.stroke_width,
        }
    }
}

impl From<SimpleStyle> for carto_session::SimpleStyle {
    fn from(s: SimpleStyle) -> Self {
        carto_session::SimpleStyle {
            fill: s.fill.map(Into::into),
            stroke: s.stroke.map(Into::into),
            stroke_width: s.stroke_width,
        }
    }
}

/// Whether the canvas view is moving; see `Engine.render_into_texture`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum CanvasFrame {
    /// Mid-gesture or mid-resize: the engine may draw its cached scene
    /// scaled and moved into the frame instead of rebuilding it.
    Live,
    /// The view at rest: drawn from a scene built for exactly this extent
    /// and size.
    Settled,
}

impl From<CanvasFrame> for carto_session::FrameKind {
    fn from(f: CanvasFrame) -> Self {
        match f {
            CanvasFrame::Live => carto_session::FrameKind::Live,
            CanvasFrame::Settled => carto_session::FrameKind::Settled,
        }
    }
}

/// The extent a `width`×`height` canvas (points) shows for `extent`: grown to
/// its aspect ratio around the centre, as the engine draws it. Measure pans
/// and zoom anchors against this.
#[uniffi::export]
pub fn fit_view_extent(extent: ViewExtent, width: f64, height: f64) -> ViewExtent {
    carto_session::fit_extent(extent.into(), width, height).into()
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

    /// Problems in the last scene drawn by `render_png` or
    /// `render_into_texture` that did not stop it, one line each: e.g. a
    /// layer whose style SQL DuckDB rejected (drawn with defaults instead),
    /// or features whose SQL gave no usable colour. Empty after a clean
    /// render.
    pub fn last_render_warnings(&self) -> Vec<String> {
        self.session
            .lock()
            .map(|s| s.last_render_warnings())
            .unwrap_or_default()
    }

    /// Draw the map at `extent` into a Metal texture, normally the current
    /// drawable of the canvas `MTKView`, with Skia's Metal backend.
    ///
    /// `device`, `queue` and `texture` are `id<MTLDevice>`,
    /// `id<MTLCommandQueue>` and `id<MTLTexture>` pointers
    /// (`Unmanaged.passUnretained(x).toOpaque()`) that stay alive for the
    /// call. The texture comes from that device, is `width`×`height` pixels in
    /// `.bgra8Unorm` and not framebuffer-only. `scale` is pixels per point.
    /// The drawing is submitted to `queue`; present the drawable with a
    /// command buffer from the same queue so it runs after the drawing. Keep
    /// passing the same device and queue: the engine keeps one GPU context
    /// for them. Call from one thread (the main thread in the app).
    ///
    /// `extent` is drawn grown to the texture's aspect (`fit_view_extent`).
    /// Pass `frame: .live` while a gesture or a resize is under way, so the
    /// cached scene is reused, and `.settled` once the view is at rest, which
    /// rebuilds the scene for the final extent and size if needed.
    #[allow(clippy::too_many_arguments)]
    pub fn render_into_texture(
        &self,
        device: u64,
        queue: u64,
        texture: u64,
        width: u32,
        height: u32,
        scale: f64,
        extent: ViewExtent,
        frame: CanvasFrame,
    ) -> Result<(), EngineError> {
        if device == 0 || queue == 0 || texture == 0 {
            return Err(EngineError::Failed("null Metal object".into()));
        }
        let handle = |p: u64| std::ptr::with_exposed_provenance::<std::ffi::c_void>(p as usize);
        let target = MetalTarget {
            device: handle(device),
            queue: handle(queue),
            texture: handle(texture),
            width,
            height,
        };
        // SAFETY: the Swift caller passes live Metal objects as documented
        // above; UniFFI cannot express that contract in the signature.
        self.with(|s| unsafe { s.render_into_texture(&target, scale, extent.into(), frame.into()) })
    }

    /// The vector layer's style as JSON.
    pub fn get_style(&self, layer_id: String) -> Result<String, EngineError> {
        self.with(|s| s.style_json(&layer_id))
    }

    /// Replace the vector layer's style with validated JSON as one undo
    /// step. Returns `false` when the style is unchanged (no undo step).
    pub fn set_style(&self, layer_id: String, json: String) -> Result<bool, EngineError> {
        self.with(|s| s.set_style_json(&layer_id, &json))
    }

    /// Fill, stroke and stroke width of the layer's first rule, or `None`
    /// when any of them is a SQL expression.
    pub fn simple_style(&self, layer_id: String) -> Result<Option<SimpleStyle>, EngineError> {
        self.with(|s| s.simple_style(&layer_id).map(|o| o.map(Into::into)))
    }

    /// Set the non-`None` fields of `style` on the layer's first rule as one
    /// undo step. Returns `false` when nothing changed (no undo step).
    pub fn set_simple_style(
        &self,
        layer_id: String,
        style: SimpleStyle,
    ) -> Result<bool, EngineError> {
        self.with(|s| s.set_simple_style(&layer_id, &style.into()))
    }

    /// Change the map CRS (`EPSG:8857`, `ESRI:54030`, a PROJ string, WKT) and
    /// zoom to the data in it, as one undo step. Returns `false` when the
    /// project is already in that CRS (no undo step); invalid input changes
    /// nothing.
    pub fn set_crs(&self, crs: String) -> Result<bool, EngineError> {
        self.with(|s| s.set_crs(&crs))
    }

    /// The map CRS, e.g. `EPSG:3857`.
    pub fn crs(&self) -> String {
        self.session.lock().map(|s| s.crs()).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LAYER: &str = "6a1f0f0e-8d3b-4c55-9a51-2b7f1e0c9d41";

    /// The canvas measures gestures against this extent.
    #[test]
    fn fit_view_extent_grows_the_extent_to_the_canvas_aspect() {
        let square = ViewExtent {
            min_x: 0.0,
            min_y: 0.0,
            max_x: 10.0,
            max_y: 10.0,
        };
        let f = fit_view_extent(square, 300.0, 150.0);
        assert_eq!(
            (f.min_x, f.min_y, f.max_x, f.max_y),
            (-5.0, 0.0, 15.0, 10.0)
        );
        let f = fit_view_extent(square, 0.0, 150.0);
        assert_eq!((f.min_x, f.max_x), (0.0, 10.0), "an empty canvas");
    }

    /// The app's path: select a polygon layer, change its fill, undo.
    #[test]
    fn simple_style_edit_and_undo_through_the_engine() {
        let engine = Engine::new();
        let project = format!(
            r##"{{"schema_version": 1, "name": "t", "crs": {{"kind": "epsg", "code": 3857}},
            "view": {{"extent": {{"min_x": 0, "min_y": 0, "max_x": 1, "max_y": 1}}, "rotation_deg": 0}},
            "layers": [{{"id": "{LAYER}", "name": "Countries", "type": "vector",
                "source": {{"kind": "table", "table": "countries", "geometry_column": "geom",
                    "crs": {{"kind": "epsg", "code": 4326}}}},
                "style": {{"rules": [{{"name": "default", "symbol": {{"layers": [
                    {{"type": "fill", "color": "#cfd8dc"}},
                    {{"type": "stroke", "color": "#455a64", "width": 0.6}}]}}}}]}}}}]}}"##
        );
        engine.load_project_json(project).unwrap();
        let before = engine.simple_style(LAYER.into()).unwrap().unwrap();
        assert_eq!(
            before.fill,
            Some(StyleColor {
                r: 0xcf,
                g: 0xd8,
                b: 0xdc,
                a: 255
            })
        );
        assert_eq!(before.stroke_width, Some(0.6));

        let red = StyleColor {
            r: 255,
            g: 0,
            b: 0,
            a: 128,
        };
        let edit = SimpleStyle {
            fill: Some(red),
            ..before
        };
        assert!(engine.set_simple_style(LAYER.into(), edit).unwrap());
        assert!(!engine.set_simple_style(LAYER.into(), edit).unwrap());
        assert!(
            engine
                .get_style(LAYER.into())
                .unwrap()
                .contains("\"#ff000080\"")
        );

        assert_eq!(engine.undo().unwrap().as_deref(), Some("Change style"));
        assert_eq!(engine.simple_style(LAYER.into()).unwrap(), Some(before));
        engine.redo().unwrap();
        assert_eq!(engine.simple_style(LAYER.into()).unwrap(), Some(edit));

        let err = engine
            .set_style(LAYER.into(), "{\"rules\": 1}".into())
            .unwrap_err();
        assert!(err.to_string().starts_with("invalid style JSON"));
    }

    /// The app's Map › Projection path: choosing the current CRS, however it
    /// is spelled, is not an undo step, and an invalid CRS is an error whose
    /// message the app shows as is.
    #[test]
    fn set_crs_reports_unchanged_and_invalid() {
        let engine = Engine::new();
        assert_eq!(engine.crs(), "EPSG:3857");
        for same in ["EPSG:3857", "3857", "epsg:3857"] {
            assert!(!engine.set_crs(same.into()).unwrap(), "{same}");
        }
        assert!(!engine.can_undo());
        let err = engine.set_crs("EPSG:999999".into()).unwrap_err();
        assert_eq!(
            err.to_string(),
            "“EPSG:999999” is not a usable map projection: PROJ does not recognise it"
        );
        assert_eq!(engine.crs(), "EPSG:3857");
        assert!(!engine.can_undo());
    }
}
