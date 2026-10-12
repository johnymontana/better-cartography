//! Native handles expose the same immutable preparation and short publication
//! as the CLI. No background worker captures or locks Engine while doing I/O.
use super::*;

#[derive(Debug, Clone, Copy, uniffi::Enum)]
pub enum TerrainRetouchKindSpec {
    Shade,
    Mask,
}
impl From<TerrainRetouchKindSpec> for core::TerrainRetouchKind {
    fn from(v: TerrainRetouchKindSpec) -> Self {
        match v {
            TerrainRetouchKindSpec::Shade => Self::Shade,
            TerrainRetouchKindSpec::Mask => Self::Mask,
        }
    }
}
#[derive(Debug, Clone, Copy, uniffi::Enum)]
pub enum TerrainBrushModeSpec {
    Lighten,
    Darken,
    EraseShade,
    PaintMask,
    EraseMask,
}
impl From<TerrainBrushModeSpec> for core::TerrainBrushMode {
    fn from(v: TerrainBrushModeSpec) -> Self {
        match v {
            TerrainBrushModeSpec::Lighten => Self::Lighten,
            TerrainBrushModeSpec::Darken => Self::Darken,
            TerrainBrushModeSpec::EraseShade => Self::EraseShade,
            TerrainBrushModeSpec::PaintMask => Self::PaintMask,
            TerrainBrushModeSpec::EraseMask => Self::EraseMask,
        }
    }
}
#[derive(Debug, Clone, uniffi::Record)]
pub struct TerrainBrushPointSpec {
    pub x: i64,
    pub y: i64,
}
#[derive(Debug, Clone, uniffi::Record)]
pub struct TerrainStrokeSpec {
    pub mode: TerrainBrushModeSpec,
    pub radius_m: f64,
    pub hardness: f64,
    pub strength: f64,
    pub points: Vec<TerrainBrushPointSpec>,
}
impl From<TerrainStrokeSpec> for core::TerrainStrokeV1 {
    fn from(v: TerrainStrokeSpec) -> Self {
        Self {
            version: core::RETOUCH_VERSION,
            mode: v.mode.into(),
            brush: core::TerrainBrushV1 {
                radius_m: v.radius_m,
                hardness: v.hardness,
                strength: v.strength,
            },
            points: v
                .points
                .into_iter()
                .map(|p| core::TerrainEditPoint { x: p.x, y: p.y })
                .collect(),
        }
    }
}
#[derive(Debug, Clone, uniffi::Record)]
pub struct TerrainMapBrushPointSpec {
    pub x: f64,
    pub y: f64,
}
#[derive(Debug, Clone, uniffi::Record)]
pub struct TerrainBrushPathSpec {
    pub mode: TerrainBrushModeSpec,
    pub radius_m: f64,
    pub hardness: f64,
    pub strength: f64,
    pub points: Vec<TerrainMapBrushPointSpec>,
}
#[derive(Debug, Clone, uniffi::Record)]
pub struct TerrainRetouchLayerSpec {
    pub id: String,
    pub kind: TerrainRetouchKindSpec,
    pub enabled: bool,
    pub resolution_m: f64,
    pub manifest_sha256: Option<String>,
}
#[derive(uniffi::Object)]
pub struct TerrainStrokeControl {
    control: core::TerrainReadControl,
}
#[uniffi::export]
impl TerrainStrokeControl {
    #[uniffi::constructor]
    pub fn new() -> Result<Arc<Self>, EngineError> {
        Ok(Arc::new(Self {
            control: carto_session::terrain_render::terrain_authoring_control().map_err(failed)?,
        }))
    }
    pub fn cancel(&self) {
        self.control.cancel();
    }
    pub fn is_cancelled(&self) -> bool {
        self.control.check_cancelled().is_err()
    }
}
#[derive(uniffi::Object)]
pub struct TerrainStrokeHandle {
    token: core::TerrainStrokeToken,
}
#[derive(uniffi::Object)]
pub struct TerrainStrokeCaptureHandle {
    capture: Mutex<Option<core::TerrainStrokeCapture>>,
}
#[derive(uniffi::Object)]
pub struct PreparedTerrainStrokeHandle {
    prepared: Mutex<Option<core::PreparedTerrainStroke>>,
}
#[uniffi::export]
impl TerrainStrokeCaptureHandle {
    /// Worker only; single use even when decoding or cancellation fails.
    pub fn prepare(&self) -> Result<Arc<PreparedTerrainStrokeHandle>, EngineError> {
        let capture = self
            .capture
            .lock()
            .map_err(failed)?
            .take()
            .ok_or_else(|| failed("stroke capture already consumed"))?;
        let prepared = capture.prepare().map_err(failed)?;
        Ok(Arc::new(PreparedTerrainStrokeHandle {
            prepared: Mutex::new(Some(prepared)),
        }))
    }
}
#[uniffi::export]
impl Engine {
    /// Shared domain validation for pending native numeric fields, before any
    /// pointer gesture or prepared resource exists.
    pub fn validate_terrain_brush(
        &self,
        radius_m: f64,
        hardness: f64,
        strength: f64,
    ) -> Result<(), EngineError> {
        core::TerrainBrushV1 {
            radius_m,
            hardness,
            strength,
        }
        .validate()
        .map_err(failed)
    }
    pub fn terrain_retouch_layers(
        &self,
        layer: String,
    ) -> Result<Vec<TerrainRetouchLayerSpec>, EngineError> {
        self.with(|s| {
            Ok(s.terrain_document(&layer)?
                .retouch
                .into_iter()
                .map(|l| TerrainRetouchLayerSpec {
                    id: l.id.0.to_string(),
                    kind: match l.kind {
                        core::TerrainRetouchKind::Shade => TerrainRetouchKindSpec::Shade,
                        core::TerrainRetouchKind::Mask => TerrainRetouchKindSpec::Mask,
                    },
                    enabled: l.enabled,
                    resolution_m: l.grid.resolution_m,
                    manifest_sha256: l.manifest.map(|f| f.sha256),
                })
                .collect())
        })
    }
    /// Map coordinates are captured with the current display CRS. The worker
    /// resolves/converts them; native pointer code does not implement PROJ math.
    pub fn capture_terrain_brush_path(
        &self,
        gesture: Arc<TerrainStrokeHandle>,
        path: TerrainBrushPathSpec,
        control: Arc<TerrainStrokeControl>,
    ) -> Result<Arc<TerrainStrokeCaptureHandle>, EngineError> {
        if path.points.len() > core::RETOUCH_MAX_POINTS_PER_STROKE {
            return Err(failed("a brush path may contain at most 8192 points"));
        }
        let path = core::TerrainBrushPath {
            mode: path.mode.into(),
            brush: core::TerrainBrushV1 {
                radius_m: path.radius_m,
                hardness: path.hardness,
                strength: path.strength,
            },
            points: path.points.into_iter().map(|p| [p.x, p.y]).collect(),
        };
        let capture =
            self.with(|s| s.capture_terrain_brush_path(gesture.token, &path, &control.control))?;
        Ok(Arc::new(TerrainStrokeCaptureHandle {
            capture: Mutex::new(Some(capture)),
        }))
    }
    pub fn add_terrain_retouch(
        &self,
        layer: String,
        kind: TerrainRetouchKindSpec,
        shade: Option<TerrainInputSpec>,
    ) -> Result<String, EngineError> {
        let shade = shade.map(TryInto::try_into).transpose()?;
        self.with(|s| s.add_terrain_retouch(&layer, kind.into(), shade))
            .map(|id| id.0.to_string())
    }
    pub fn begin_terrain_stroke(
        &self,
        layer: String,
        edits: String,
    ) -> Result<Arc<TerrainStrokeHandle>, EngineError> {
        let edits = core::TerrainRetouchId(edits.parse().map_err(failed)?);
        Ok(Arc::new(TerrainStrokeHandle {
            token: self.with(|s| s.begin_terrain_stroke(&layer, edits))?,
        }))
    }
    pub fn capture_terrain_stroke(
        &self,
        gesture: Arc<TerrainStrokeHandle>,
        stroke: TerrainStrokeSpec,
        control: Arc<TerrainStrokeControl>,
    ) -> Result<Arc<TerrainStrokeCaptureHandle>, EngineError> {
        if stroke.points.len() > core::RETOUCH_MAX_POINTS_PER_STROKE {
            return Err(failed("a stroke may contain at most 8192 points"));
        }
        let stroke = stroke.into();
        let capture =
            self.with(|s| s.capture_terrain_stroke(gesture.token, &stroke, &control.control))?;
        Ok(Arc::new(TerrainStrokeCaptureHandle {
            capture: Mutex::new(Some(capture)),
        }))
    }
    pub fn preview_terrain_stroke(
        &self,
        prepared: Arc<PreparedTerrainStrokeHandle>,
    ) -> Result<(), EngineError> {
        let prepared = prepared
            .prepared
            .lock()
            .map_err(failed)?
            .take()
            .ok_or_else(|| failed("prepared stroke already consumed"))?;
        self.with(|s| s.preview_terrain_stroke(prepared))
    }
    pub fn validate_terrain_stroke(
        &self,
        gesture: Arc<TerrainStrokeHandle>,
    ) -> Result<(), EngineError> {
        self.with(|s| s.validate_terrain_stroke(gesture.token))
    }
    pub fn commit_terrain_stroke(
        &self,
        gesture: Arc<TerrainStrokeHandle>,
    ) -> Result<bool, EngineError> {
        self.with(|s| s.commit_terrain_stroke(gesture.token))
    }
    pub fn cancel_terrain_stroke(
        &self,
        gesture: Arc<TerrainStrokeHandle>,
    ) -> Result<(), EngineError> {
        self.with(|s| {
            s.cancel_terrain_stroke(gesture.token);
            Ok(())
        })
    }
    pub fn set_terrain_retouch_enabled(
        &self,
        layer: String,
        edits: String,
        enabled: bool,
    ) -> Result<bool, EngineError> {
        let edits = core::TerrainRetouchId(edits.parse().map_err(failed)?);
        self.with(|s| s.set_terrain_retouch_enabled(&layer, edits, enabled))
    }
    pub fn reset_terrain_retouch(&self, layer: String, edits: String) -> Result<bool, EngineError> {
        let edits = core::TerrainRetouchId(edits.parse().map_err(failed)?);
        self.with(|s| s.reset_terrain_retouch(&layer, edits))
    }
    pub fn set_terrain_compare_without_retouch(
        &self,
        layer: String,
        enabled: bool,
    ) -> Result<bool, EngineError> {
        self.with(|s| s.set_terrain_compare_without_retouch(&layer, enabled))
    }
}
