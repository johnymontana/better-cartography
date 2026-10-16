//! Thin immutable-export adapter. Preparation is deliberately outside Engine's
//! Session mutex. Native UI captures metadata synchronously after flushing
//! pending edits, then prepares and publishes the capture on a worker.
use crate::{
    Engine, EngineError, ExportListener, ExportSize, RasterExportOptions, SvgExportOptions,
    ViewExtent,
};
use carto_session::map_export as shared;
use std::{
    path::Path,
    sync::{Arc, Mutex},
};

#[derive(uniffi::Object)]
pub struct MapExportControl {
    control: shared::MapExportControl,
}
#[uniffi::export]
impl MapExportControl {
    /// Create before preparation so Cancel covers SQL and native source work.
    #[uniffi::constructor]
    pub fn new() -> Result<Arc<Self>, EngineError> {
        Ok(Arc::new(Self {
            control: shared::MapExportControl::new()?,
        }))
    }
    /// Opt-in fixed-size telemetry; call before capture. This uses the shared
    /// export control, including partial timing evidence after an error.
    pub fn enable_timings(&self) -> Result<(), EngineError> {
        self.control.enable_timings()?;
        Ok(())
    }
    pub fn timing_report_json(&self) -> Result<Option<String>, EngineError> {
        self.control
            .timings()
            .map(|timing| {
                serde_json::to_string(&timing).map_err(|e| EngineError::Failed(e.to_string()))
            })
            .transpose()
    }
    pub fn cancel(&self) {
        self.control.cancel();
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum MapExportCommitState {
    Uncommitted,
    Committed,
    RecoveryRequired,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct MapExportResult {
    pub state: MapExportCommitState,
    /// Committed artifacts, or only unresolved targets on RecoveryRequired.
    pub files: Vec<String>,
    pub diagnostic: Option<String>,
    pub recovery_directory: Option<String>,
    pub cancelled: bool,
    pub warnings: Vec<String>,
    pub width: u32,
    pub height: u32,
    pub dpi: f64,
    pub extent: ViewExtent,
    pub terrain_color_bits: u8,
}
impl From<shared::MapExportResult> for MapExportResult {
    fn from(result: shared::MapExportResult) -> Self {
        Self {
            state: match result.publication.state {
                shared::ExportCommitState::Uncommitted => MapExportCommitState::Uncommitted,
                shared::ExportCommitState::Committed => MapExportCommitState::Committed,
                shared::ExportCommitState::RecoveryRequired => {
                    MapExportCommitState::RecoveryRequired
                }
            },
            files: result
                .publication
                .files
                .into_iter()
                .map(|p| p.to_string_lossy().into_owned())
                .collect(),
            diagnostic: result.publication.diagnostic,
            recovery_directory: result
                .publication
                .recovery_directory
                .map(|p| p.to_string_lossy().into_owned()),
            cancelled: result.cancelled,
            warnings: result.warnings,
            width: result.layout.width,
            height: result.layout.height,
            dpi: result.layout.dpi,
            extent: result.layout.extent.into(),
            terrain_color_bits: result.terrain_color_bits,
        }
    }
}

/// Checked physical layout shared with the native options preview. This uses
/// the same rounding and aspect-fit as the job and performs no I/O.
#[derive(Debug, Clone, uniffi::Record)]
pub struct MapExportLayout {
    pub width: u32,
    pub height: u32,
    pub page_width_points: f64,
    pub page_height_points: f64,
    pub pixel_width_map_units: f64,
    pub pixel_height_map_units: f64,
    pub extent: ViewExtent,
}
#[uniffi::export]
pub fn map_export_layout(
    size: ExportSize,
    extent: ViewExtent,
) -> Result<MapExportLayout, EngineError> {
    let layout = shared::ExportLayout::new(size.into(), extent.into())?;
    let [x, y] = layout.pixel_size();
    Ok(MapExportLayout {
        width: layout.width,
        height: layout.height,
        page_width_points: layout.page_points[0],
        page_height_points: layout.page_points[1],
        pixel_width_map_units: x,
        pixel_height_map_units: y,
        extent: layout.extent.into(),
    })
}

/// Coordinate mode only; physical sizing remains in the existing options.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum MapExportExtentMode {
    CurrentView,
    AllLayers,
    Custom,
}
impl From<MapExportExtentMode> for shared::MapExportExtentMode {
    fn from(value: MapExportExtentMode) -> Self {
        match value {
            MapExportExtentMode::CurrentView => Self::CurrentView,
            MapExportExtentMode::AllLayers => Self::AllLayers,
            MapExportExtentMode::Custom => Self::Custom,
        }
    }
}
#[derive(uniffi::Object)]
pub struct MapExportCoordinateContext {
    context: shared::MapExportCoordinateContext,
}
#[uniffi::export]
impl MapExportCoordinateContext {
    pub fn view_extent(&self) -> ViewExtent {
        self.context.view_extent().into()
    }
}
#[derive(Clone, uniffi::Record)]
pub struct MapExportAllLayersBounds {
    pub context: Arc<MapExportCoordinateContext>,
    pub extent: Option<ViewExtent>,
}

/// Metadata-only durable inputs. Native UI creates this synchronously after
/// draft preflight, without yielding to a detached task between the two steps.
/// It owns no running query or encoder and can be dropped without file effects.
#[derive(uniffi::Object)]
pub struct MapExportCapture {
    capture: Mutex<Option<shared::MapExportCapture>>,
    job_id: String,
}

/// One published immutable snapshot, independent of subsequent document edits
/// and close. One-shot execution prevents concurrent reuse of native contexts.
#[derive(uniffi::Object)]
pub struct MapExportJob {
    job: Mutex<Option<shared::MapExportJob>>,
    job_id: String,
}
impl MapExportCapture {
    fn new(capture: shared::MapExportCapture) -> Arc<Self> {
        Arc::new(MapExportCapture {
            job_id: capture
                .job_id()
                .map(ToString::to_string)
                .unwrap_or_default(),
            capture: Mutex::new(Some(capture)),
        })
    }
}
#[uniffi::export]
impl MapExportCapture {
    /// The export's job in `Engine.job_list` (#497); it stays queued until
    /// `Engine.prepare_captured_map_export` starts it.
    pub fn job_id(&self) -> String {
        self.job_id.clone()
    }
}
#[uniffi::export]
impl MapExportJob {
    /// The export's job in `Engine.job_list` (#497).
    pub fn job_id(&self) -> String {
        self.job_id.clone()
    }
    /// All writer failures return a typed uncommitted/recovery outcome. An API
    /// misuse (running a consumed job again) throws and does not touch files.
    pub fn run(
        &self,
        path: String,
        listener: Option<Arc<dyn ExportListener>>,
    ) -> Result<MapExportResult, EngineError> {
        let job = self
            .job
            .lock()
            .map_err(|_| EngineError::Failed("export job lock poisoned".into()))?
            .take()
            .ok_or_else(|| EngineError::Failed("export job has already run".into()))?;
        Ok(job
            .run(Path::new(&path), &mut |progress| {
                listener
                    .as_ref()
                    .is_none_or(|l| l.progress(progress.done_rows, progress.total_rows))
            })
            .into())
    }
}

impl Engine {
    fn prepare_map_export(
        &self,
        options: shared::MapExportOptions,
        control: &MapExportControl,
    ) -> Result<Arc<MapExportJob>, EngineError> {
        self.prepare_captured_map_export(self.capture_map_export(options, control)?)
    }

    fn capture_map_export(
        &self,
        options: shared::MapExportOptions,
        control: &MapExportControl,
    ) -> Result<Arc<MapExportCapture>, EngineError> {
        let capture = self.with(|session| session.capture_map_export(options, &control.control))?;
        Ok(MapExportCapture::new(capture))
    }
}
#[uniffi::export]
impl Engine {
    /// Bounded metadata only; safe directly after MainActor draft preflight.
    pub fn map_export_coordinate_context(
        &self,
    ) -> Result<Arc<MapExportCoordinateContext>, EngineError> {
        Ok(Arc::new(MapExportCoordinateContext {
            context: self.with(|s| s.map_export_coordinate_context())?,
        }))
    }

    pub fn refresh_map_export_coordinate_context(
        &self,
        opening: Arc<MapExportCoordinateContext>,
    ) -> Result<Arc<MapExportCoordinateContext>, EngineError> {
        Ok(Arc::new(MapExportCoordinateContext {
            context: self.with(|s| s.refresh_map_export_coordinate_context(&opening.context))?,
        }))
    }

    /// Worker-only: bounds and proof are obtained together. Includes ordinary
    /// raster metadata/SQL; the native sheet never calls this on MainActor.
    pub fn map_export_all_layers_bounds(
        &self,
        context: Arc<MapExportCoordinateContext>,
        control: Arc<MapExportControl>,
    ) -> Result<MapExportAllLayersBounds, EngineError> {
        let capture = self
            .with(|s| s.capture_map_export_all_layers_bounds(&context.context, &control.control))?;
        let prepared = capture.prepare()?;
        let value = self.with(|s| s.finish_map_export_all_layers_bounds(prepared))?;
        Ok(MapExportAllLayersBounds {
            context: Arc::new(MapExportCoordinateContext {
                context: value.context,
            }),
            extent: value.extent.map(Into::into),
        })
    }

    pub fn validate_map_export_extent(
        &self,
        context: Arc<MapExportCoordinateContext>,
        mode: MapExportExtentMode,
        extent: Option<ViewExtent>,
    ) -> Result<ViewExtent, EngineError> {
        Ok(self
            .with(|s| {
                s.validate_map_export_extent(&context.context, mode.into(), extent.map(Into::into))
            })?
            .into())
    }

    pub fn capture_map_raster_export_with_context(
        &self,
        options: RasterExportOptions,
        terrain_layer: Option<String>,
        control: Arc<MapExportControl>,
        context: Arc<MapExportCoordinateContext>,
        mode: MapExportExtentMode,
    ) -> Result<Arc<MapExportCapture>, EngineError> {
        let options = raster_options(options, terrain_layer)?;
        let capture = self.with(|s| {
            s.capture_map_export_with_context(
                options,
                &context.context,
                mode.into(),
                &control.control,
            )
        })?;
        Ok(MapExportCapture::new(capture))
    }

    pub fn capture_map_svg_export_with_context(
        &self,
        size: ExportSize,
        options: SvgExportOptions,
        terrain_layer: Option<String>,
        control: Arc<MapExportControl>,
        context: Arc<MapExportCoordinateContext>,
        mode: MapExportExtentMode,
    ) -> Result<Arc<MapExportCapture>, EngineError> {
        let options = svg_options(size, options, terrain_layer)?;
        let capture = self.with(|s| {
            s.capture_map_export_with_context(
                options,
                &context.context,
                mode.into(),
                &control.control,
            )
        })?;
        Ok(MapExportCapture::new(capture))
    }

    /// Preserve terrain-free M1 feature support, adding only the same atomic
    /// coordinate admission. This entire method runs on the export worker.
    pub fn prepare_raster_export_with_context(
        &self,
        options: RasterExportOptions,
        context: Arc<MapExportCoordinateContext>,
        mode: MapExportExtentMode,
    ) -> Result<Arc<crate::RasterExportJob>, EngineError> {
        let mut options: carto_session::RasterExportOptions = options.into();
        let bounds_control = (mode == MapExportExtentMode::AllLayers)
            .then(shared::MapExportControl::new)
            .transpose()?;
        let verification = self.with(|s| {
            options.extent = Some(s.validate_map_export_extent(
                &context.context,
                mode.into(),
                options.extent,
            )?);
            bounds_control
                .as_ref()
                .map(|control| s.capture_map_export_bounds_verification(&context.context, control))
                .transpose()
        })?;
        if let Some(verification) = &verification {
            verification.verify()?;
        }
        let job = self.with(|s| {
            s.validate_map_export_extent(&context.context, mode.into(), options.extent)?;
            s.prepare_raster_export(&options)
        })?;
        if let Some(verification) = &verification {
            verification.verify()?;
        }
        self.with(|s| s.validate_map_export_extent(&context.context, mode.into(), options.extent))?;
        Ok(Arc::new(crate::RasterExportJob {
            job,
            jobs: self.jobs.clone(),
        }))
    }

    pub fn prepare_svg_export_with_context(
        &self,
        width: u32,
        height: u32,
        options: SvgExportOptions,
        context: Arc<MapExportCoordinateContext>,
        mode: MapExportExtentMode,
    ) -> Result<Arc<crate::SvgExportJob>, EngineError> {
        let mut options: carto_session::SvgExportOptions = options.into();
        let bounds_control = (mode == MapExportExtentMode::AllLayers)
            .then(shared::MapExportControl::new)
            .transpose()?;
        let (snapshot, verification) = self.with(|s| {
            options.extent = Some(s.validate_map_export_extent(
                &context.context,
                mode.into(),
                options.extent,
            )?);
            let verification = bounds_control
                .as_ref()
                .map(|control| s.capture_map_export_bounds_verification(&context.context, control))
                .transpose()?;
            Ok((
                s.snapshot_svg_export(width, height, &options)?,
                verification,
            ))
        })?;
        let version = snapshot.data_version();
        if let Some(verification) = &verification {
            verification.verify()?;
        }
        let result = snapshot.prepare();
        if let Some(verification) = &verification {
            verification.verify()?;
        }
        self.with(|s| {
            s.validate_map_export_extent(&context.context, mode.into(), options.extent)?;
            s.complete_svg_export(version, &result)
        })?;
        Ok(Arc::new(crate::SvgExportJob {
            job: result?,
            jobs: self.jobs.clone(),
        }))
    }

    /// Select the bounded terrain path while retaining M1 export capabilities
    /// for terrain-free maps. A physical SVG page is an explicit separate opt-in.
    pub fn has_terrain_layers(&self) -> Result<bool, EngineError> {
        self.with(|session| Ok(session.has_terrain_layers()))
    }

    /// Prepare off-main, then publish against this Engine's current durable
    /// model and database epoch. Consumes the capture even on cancellation or
    /// stale-input refusal; a new attempt must flush drafts and capture again.
    pub fn prepare_captured_map_export(
        &self,
        capture: Arc<MapExportCapture>,
    ) -> Result<Arc<MapExportJob>, EngineError> {
        let capture = capture
            .capture
            .lock()
            .map_err(|_| EngineError::Failed("export capture lock poisoned".into()))?
            .take()
            .ok_or_else(|| {
                EngineError::Failed("export capture has already been prepared".into())
            })?;
        let prepared = capture.prepare()?;
        let job = self.with(|session| session.finish_map_export(prepared))?;
        Ok(Arc::new(MapExportJob {
            job_id: job.job_id().map(ToString::to_string).unwrap_or_default(),
            job: Mutex::new(Some(job)),
        }))
    }

    /// Metadata-only: call on the main actor immediately after pending-draft
    /// preflight. SQL, source opening and scene construction run in prepare.
    pub fn capture_map_raster_export(
        &self,
        options: RasterExportOptions,
        terrain_layer: Option<String>,
        control: Arc<MapExportControl>,
    ) -> Result<Arc<MapExportCapture>, EngineError> {
        self.capture_map_export(raster_options(options, terrain_layer)?, &control)
    }

    /// SVG's physical page is independent of the embedded relief raster DPI.
    pub fn capture_map_svg_export(
        &self,
        size: ExportSize,
        options: SvgExportOptions,
        terrain_layer: Option<String>,
        control: Arc<MapExportControl>,
    ) -> Result<Arc<MapExportCapture>, EngineError> {
        self.capture_map_export(svg_options(size, options, terrain_layer)?, &control)
    }

    /// Combined worker convenience API for callers without pending UI drafts.
    pub fn prepare_map_raster_export(
        &self,
        options: RasterExportOptions,
        terrain_layer: Option<String>,
        control: Arc<MapExportControl>,
    ) -> Result<Arc<MapExportJob>, EngineError> {
        self.prepare_map_export(raster_options(options, terrain_layer)?, &control)
    }

    pub fn prepare_map_svg_export(
        &self,
        size: ExportSize,
        options: SvgExportOptions,
        terrain_layer: Option<String>,
        control: Arc<MapExportControl>,
    ) -> Result<Arc<MapExportJob>, EngineError> {
        self.prepare_map_export(svg_options(size, options, terrain_layer)?, &control)
    }
}

fn layer_id(id: Option<String>) -> Result<Option<shared::LayerId>, EngineError> {
    id.map(|id| {
        id.parse()
            .map_err(|_| EngineError::Failed("invalid terrain layer ID".into()))
    })
    .transpose()
}
fn raster_options(
    options: RasterExportOptions,
    terrain_layer: Option<String>,
) -> Result<shared::MapExportOptions, EngineError> {
    let mut options =
        shared::MapExportOptions::from(carto_session::RasterExportOptions::from(options));
    options.terrain_layer = layer_id(terrain_layer)?;
    Ok(options)
}
fn svg_options(
    size: ExportSize,
    options: SvgExportOptions,
    terrain_layer: Option<String>,
) -> Result<shared::MapExportOptions, EngineError> {
    let options: carto_session::SvgExportOptions = options.into();
    Ok(shared::MapExportOptions {
        size: size.into(),
        extent: options.extent,
        format: shared::MapExportFormat::Svg(options),
        terrain_layer: layer_id(terrain_layer)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{RasterFormat, StyleColor};
    mod fixture {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../testdata/terrain/export/adapter_fixture.rs"
        ));
    }

    #[test]
    fn map_export_ffi_pixels_and_georeferencing_equal_session_and_survive_a_newer_edit() {
        let directory = tempfile::tempdir().unwrap();
        let package = directory.path().join("map.bcarto");
        let (session, id) = fixture::create(&package, &directory.path().join("dem.tif"));
        let expected = directory.path().join("session.png");
        fixture::shared_png(&session, &expected);
        let engine = Engine::new();
        engine
            .open_package(package.to_string_lossy().into_owned())
            .unwrap();
        let refused = engine.render_png(65, 67).unwrap_err().to_string();
        assert!(refused.contains("prepared Final scene"), "{refused}");
        assert!(refused.contains("Engine.render_map_png"), "{refused}");
        let control = MapExportControl::new().unwrap();
        let job = engine
            .prepare_map_raster_export(
                RasterExportOptions {
                    format: RasterFormat::Png,
                    size: ExportSize::Pixels {
                        width: 65,
                        height: 67,
                        dpi: 150.,
                    },
                    bits: 8,
                    background: None,
                    world_file: true,
                    extent: None,
                },
                None,
                control,
            )
            .unwrap();
        engine.set_layer_opacity(id, 0.1).unwrap();
        let before = engine.project_json().unwrap();
        let history = engine
            .with(|s| {
                Ok((
                    s.undo_label().map(str::to_owned),
                    s.redo_label().map(str::to_owned),
                ))
            })
            .unwrap();
        let path = directory.path().join("ffi.png");
        let result = job.run(path.to_string_lossy().into_owned(), None).unwrap();
        assert_eq!(
            result.state,
            MapExportCommitState::Committed,
            "{:?}",
            result.diagnostic
        );
        assert_eq!((result.width, result.height, result.dpi), (65, 67, 150.));
        assert_eq!(
            carto_testkit::golden::read_png(&path).unwrap().rgba,
            carto_testkit::golden::read_png(&expected).unwrap().rgba
        );
        for extension in ["pgw", "prj"] {
            assert_eq!(
                std::fs::read(path.with_extension(extension)).unwrap(),
                std::fs::read(expected.with_extension(extension)).unwrap()
            );
        }
        assert_eq!(engine.project_json().unwrap(), before);
        assert_eq!(
            engine
                .with(|s| Ok((
                    s.undo_label().map(str::to_owned),
                    s.redo_label().map(str::to_owned)
                )))
                .unwrap(),
            history
        );
        assert!(job.run(path.to_string_lossy().into_owned(), None).is_err());
    }
    #[test]
    fn accepted_editor_current_is_exported_after_original_comparison_without_extra_history() {
        let directory = tempfile::tempdir().unwrap();
        let package = directory.path().join("editor.bcarto");
        let (_, id) = fixture::create(&package, &directory.path().join("dem.tif"));
        let engine = Engine::new();
        engine
            .open_package(package.to_string_lossy().into_owned())
            .unwrap();
        let original = engine.project_json().unwrap();
        let baseline = engine.capture_terrain_editor_baseline(id.clone()).unwrap();
        let pipeline = engine.terrain_pipeline(id.clone()).unwrap();
        let edit = engine
            .begin_terrain_editor_edit(baseline.clone(), pipeline.clone(), 25_000.)
            .unwrap();
        let mut current = pipeline;
        let crate::TerrainOperationSpec::TintV1 { stops, .. } = &mut current.nodes[0].operation
        else {
            panic!("fixture has a tint output");
        };
        for stop in stops {
            stop.red = 0.;
            stop.green = 1.;
            stop.blue = 0.;
            stop.alpha = 0.5;
        }
        engine
            .preview_terrain_candidate(edit.clone(), current, 100_000.)
            .unwrap();
        engine.set_terrain_compare_original(baseline, true).unwrap();
        assert!(engine.terrain_comparing_original(id.clone()).unwrap());
        assert_eq!(engine.project_json().unwrap(), original);
        // The native document preflight accepts Current, then exits Original.
        // These are the actual merged editor/capture adapters, with no await.
        assert!(engine.commit_terrain_edit(edit).unwrap());
        engine.end_terrain_comparisons().unwrap();
        assert!(!engine.terrain_comparing_original(id).unwrap());
        let accepted = engine.project_json().unwrap();
        let history = engine
            .with(|s| {
                Ok((
                    s.undo_label().map(str::to_owned),
                    s.redo_label().map(str::to_owned),
                ))
            })
            .unwrap();
        let context = engine.map_export_coordinate_context().unwrap();
        let options = RasterExportOptions {
            format: RasterFormat::Png,
            size: ExportSize::Pixels {
                width: 65,
                height: 67,
                dpi: 150.,
            },
            bits: 8,
            background: None,
            world_file: false,
            extent: Some(context.view_extent()),
        };
        let capture = engine
            .capture_map_raster_export_with_context(
                options,
                None,
                MapExportControl::new().unwrap(),
                context,
                MapExportExtentMode::CurrentView,
            )
            .unwrap();
        let job = engine.prepare_captured_map_export(capture).unwrap();
        let output = directory.path().join("current.png");
        let result = job
            .run(output.to_string_lossy().into_owned(), None)
            .unwrap();
        assert_eq!(
            result.state,
            MapExportCommitState::Committed,
            "{:?}",
            result.diagnostic
        );
        let pixels = carto_testkit::golden::read_png(&output).unwrap();
        let mut visible = 0;
        for rgba in pixels.rgba.chunks_exact(4).filter(|p| p[3] > 0) {
            assert_eq!(
                &rgba[..3],
                &[0, 255, 0],
                "Original red/blue must never replace accepted Current"
            );
            visible += 1;
        }
        assert!(visible > 100);
        assert_eq!(engine.project_json().unwrap(), accepted);
        assert_eq!(
            engine
                .with(|s| Ok((
                    s.undo_label().map(str::to_owned),
                    s.redo_label().map(str::to_owned)
                )))
                .unwrap(),
            history
        );
        engine
            .with(|s| {
                s.undo()?;
                Ok(())
            })
            .unwrap();
        assert_eq!(
            crate::content_json(&engine.project_json().unwrap()),
            crate::content_json(&original),
            "One Undo restores the complete accepted gesture"
        );
    }

    fn options() -> RasterExportOptions {
        RasterExportOptions {
            format: RasterFormat::Png,
            size: ExportSize::Pixels {
                width: 16,
                height: 8,
                dpi: 72.,
            },
            bits: 8,
            background: Some(StyleColor {
                r: 255,
                g: 255,
                b: 255,
                a: 255,
            }),
            world_file: false,
            extent: None,
        }
    }
    #[test]
    fn map_export_cancel_covers_preparation_and_preserves_existing_file() {
        let engine = Engine::new();
        let control = MapExportControl::new().unwrap();
        control.cancel();
        assert!(
            engine
                .prepare_map_raster_export(options(), None, control)
                .is_err()
        );
        let control = MapExportControl::new().unwrap();
        let job = engine
            .prepare_map_raster_export(options(), None, control.clone())
            .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("old.png");
        std::fs::write(&path, b"existing").unwrap();
        control.cancel();
        let result = job.run(path.to_string_lossy().into_owned(), None).unwrap();
        assert_eq!(result.state, MapExportCommitState::Uncommitted);
        assert!(result.cancelled);
        assert_eq!(std::fs::read(&path).unwrap(), b"existing");
        assert!(job.run(path.to_string_lossy().into_owned(), None).is_err());
    }
    #[test]
    fn main_actor_capture_is_one_shot_and_rejects_intervening_edit_or_other_engine() {
        let engine = Engine::new();
        let control = MapExportControl::new().unwrap();
        let capture = engine
            .capture_map_raster_export(options(), None, control)
            .unwrap();
        engine
            .with(|session| {
                session.set_crs("EPSG:2056")?;
                Ok(())
            })
            .unwrap();
        assert!(engine.prepare_captured_map_export(capture.clone()).is_err());
        assert!(engine.prepare_captured_map_export(capture).is_err());
        let capture = engine
            .capture_map_raster_export(options(), None, MapExportControl::new().unwrap())
            .unwrap();
        assert!(Engine::new().prepare_captured_map_export(capture).is_err());
    }

    #[test]
    fn cancellation_after_metadata_capture_precedes_worker_preparation() {
        let engine = Engine::new();
        let control = MapExportControl::new().unwrap();
        let capture = engine
            .capture_map_raster_export(options(), None, control.clone())
            .unwrap();
        control.cancel();
        assert!(engine.prepare_captured_map_export(capture.clone()).is_err());
        assert!(engine.prepare_captured_map_export(capture).is_err());
    }
    #[test]
    fn coordinate_guard_is_atomic_and_document_specific_for_native_and_legacy_routes() {
        let engine = Engine::new();
        let context = engine.map_export_coordinate_context().unwrap();
        let mut value = options();
        value.extent = Some(context.view_extent());
        let control = MapExportControl::new().unwrap();
        assert!(
            Engine::new()
                .capture_map_raster_export_with_context(
                    value,
                    None,
                    control.clone(),
                    context.clone(),
                    MapExportExtentMode::Custom
                )
                .is_err()
        );
        engine
            .set_view_extent(ViewExtent {
                min_x: 10.,
                min_y: 20.,
                max_x: 110.,
                max_y: 70.,
            })
            .unwrap();
        assert!(
            engine
                .capture_map_raster_export_with_context(
                    value,
                    None,
                    control.clone(),
                    context.clone(),
                    MapExportExtentMode::CurrentView
                )
                .is_err()
        );
        // The M1 wrapper must reject stale coordinates before even requiring a
        // database or touching its existing feature-rich exporter.
        let error = engine
            .prepare_raster_export_with_context(value, context, MapExportExtentMode::CurrentView)
            .err()
            .unwrap()
            .to_string();
        assert!(error.contains("current view changed"), "{error}");
        let fresh = engine.map_export_coordinate_context().unwrap();
        let mut value = options();
        value.extent = Some(fresh.view_extent());
        let capture = engine
            .capture_map_raster_export_with_context(
                value,
                None,
                control,
                fresh.clone(),
                MapExportExtentMode::CurrentView,
            )
            .unwrap();
        let prepared = capture
            .capture
            .lock()
            .unwrap()
            .take()
            .unwrap()
            .prepare()
            .unwrap();
        let job = engine.with(|s| s.finish_map_export(prepared)).unwrap();
        let expected =
            shared::ExportLayout::new(options().size.into(), fresh.context.view_extent()).unwrap();
        assert_eq!(job.layout().extent, expected.extent);
        // A running export must finish/drop before replacement can retire its
        // registry. Its coordinate proof remains valid after the busy refusal.
        assert!(
            engine
                .replace_session(carto_session::Session::new("busy replacement"))
                .is_err()
        );
        drop(job);
        // Replacing the Session behind the same Engine invalidates the proof.
        engine
            .replace_session(carto_session::Session::new("replacement"))
            .unwrap();
        assert!(
            engine
                .validate_map_export_extent(
                    fresh,
                    MapExportExtentMode::Custom,
                    Some(ViewExtent {
                        min_x: 0.,
                        min_y: 0.,
                        max_x: 1.,
                        max_y: 1.
                    })
                )
                .is_err()
        );
    }
}
