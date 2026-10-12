//! Thin immutable-export adapter. Preparation is deliberately outside Engine's
//! Session mutex; native UI calls it on a worker after flushing pending edits.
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

/// One published immutable snapshot, independent of subsequent document edits
/// and close. One-shot execution prevents concurrent reuse of native contexts.
#[derive(uniffi::Object)]
pub struct MapExportJob {
    job: Mutex<Option<shared::MapExportJob>>,
}
#[uniffi::export]
impl MapExportJob {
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
        let capture = self.with(|session| session.capture_map_export(options, &control.control))?;
        let prepared = capture.prepare()?;
        let job = self.with(|session| session.finish_map_export(prepared))?;
        Ok(Arc::new(MapExportJob {
            job: Mutex::new(Some(job)),
        }))
    }
}
#[uniffi::export]
impl Engine {
    /// Select the bounded terrain path while retaining M1 export capabilities
    /// for terrain-free maps. A physical SVG page is an explicit separate opt-in.
    pub fn has_terrain_layers(&self) -> Result<bool, EngineError> {
        self.with(|session| Ok(session.has_terrain_layers()))
    }

    /// Flush pending UI edits immediately before calling, then invoke off-main.
    /// Only capture and final publication take the document lock.
    pub fn prepare_map_raster_export(
        &self,
        options: RasterExportOptions,
        terrain_layer: Option<String>,
        control: Arc<MapExportControl>,
    ) -> Result<Arc<MapExportJob>, EngineError> {
        let mut options =
            shared::MapExportOptions::from(carto_session::RasterExportOptions::from(options));
        options.terrain_layer = terrain_layer
            .map(|id| {
                id.parse()
                    .map_err(|_| EngineError::Failed("invalid terrain layer ID".into()))
            })
            .transpose()?;
        self.prepare_map_export(options, &control)
    }
    /// SVG uses the physical layout of size; DPI controls only embedded relief.
    pub fn prepare_map_svg_export(
        &self,
        size: ExportSize,
        options: SvgExportOptions,
        terrain_layer: Option<String>,
        control: Arc<MapExportControl>,
    ) -> Result<Arc<MapExportJob>, EngineError> {
        let options: carto_session::SvgExportOptions = options.into();
        self.prepare_map_export(
            shared::MapExportOptions {
                size: size.into(),
                extent: options.extent,
                format: shared::MapExportFormat::Svg(options),
                terrain_layer: terrain_layer
                    .map(|id| {
                        id.parse()
                            .map_err(|_| EngineError::Failed("invalid terrain layer ID".into()))
                    })
                    .transpose()?,
            },
            &control,
        )
    }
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
}
