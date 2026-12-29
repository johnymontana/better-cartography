//! Raster layers through the engine (#212): import, the typed raster style
//! records the inspector edits (#213), and a raster's bands for its band
//! popups. As for vector styles (`style`), the conversions are exhaustive
//! `match`es, so a new band mode or ramp kind fails to compile here until it
//! has a record.

use std::path::Path;

use carto_session::style::{
    BandStyle, Levels, RampSpec as CoreRampSpec, RasterStyle, Resampling as CoreResampling,
};

use crate::{Engine, EngineError, LayerSummary, StyleColor};

/// How source pixels are resampled to the screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum Resampling {
    Nearest,
    Bilinear,
    Cubic,
}

impl From<CoreResampling> for Resampling {
    fn from(r: CoreResampling) -> Self {
        match r {
            CoreResampling::Nearest => Resampling::Nearest,
            CoreResampling::Bilinear => Resampling::Bilinear,
            CoreResampling::Cubic => Resampling::Cubic,
        }
    }
}

impl From<Resampling> for CoreResampling {
    fn from(r: Resampling) -> Self {
        match r {
            Resampling::Nearest => CoreResampling::Nearest,
            Resampling::Bilinear => CoreResampling::Bilinear,
            Resampling::Cubic => CoreResampling::Cubic,
        }
    }
}

/// One stop of a ramp at a data value.
#[derive(Debug, Clone, Copy, PartialEq, uniffi::Record)]
pub struct RampStop {
    pub value: f64,
    pub color: StyleColor,
}

/// A single band's colour ramp: a named library ramp stretched from the
/// band style's `min` to `max`, or stops at data values, ascending.
#[derive(Debug, Clone, PartialEq, uniffi::Enum)]
pub enum RampSpec {
    Named { name: String },
    Stops { stops: Vec<RampStop> },
}

impl From<CoreRampSpec> for RampSpec {
    fn from(r: CoreRampSpec) -> Self {
        match r {
            CoreRampSpec::Named(name) => RampSpec::Named { name },
            CoreRampSpec::Stops(stops) => RampSpec::Stops {
                stops: stops
                    .into_iter()
                    .map(|(value, color)| RampStop {
                        value,
                        color: color.into(),
                    })
                    .collect(),
            },
        }
    }
}

impl From<RampSpec> for CoreRampSpec {
    fn from(r: RampSpec) -> Self {
        match r {
            RampSpec::Named { name } => CoreRampSpec::Named(name),
            RampSpec::Stops { stops } => CoreRampSpec::Stops(
                stops
                    .into_iter()
                    .map(|s| (s.value, s.color.into()))
                    .collect(),
            ),
        }
    }
}

/// Levels for an RGB raster, per channel.
#[derive(Debug, Clone, Copy, PartialEq, uniffi::Record)]
pub struct LevelsSpec {
    pub black: f64,
    pub white: f64,
    pub gamma: f64,
}

impl From<Levels> for LevelsSpec {
    fn from(l: Levels) -> Self {
        LevelsSpec {
            black: l.black,
            white: l.white,
            gamma: l.gamma,
        }
    }
}

impl From<LevelsSpec> for Levels {
    fn from(l: LevelsSpec) -> Self {
        Levels {
            black: l.black,
            white: l.white,
            gamma: l.gamma,
        }
    }
}

/// The bands a raster layer draws. Band numbers are 1-based.
#[derive(Debug, Clone, PartialEq, uniffi::Enum)]
pub enum BandStyleSpec {
    /// One band through a ramp; `min`/`max` `None` take the band's
    /// approximate statistics; `interpolate` false steps between colours.
    SingleBand {
        band: u32,
        ramp: RampSpec,
        min: Option<f64>,
        max: Option<f64>,
        interpolate: bool,
    },
    /// Three bands as red, green and blue, an optional alpha band.
    Rgb {
        red: u32,
        green: u32,
        blue: u32,
        alpha: Option<u32>,
        levels: LevelsSpec,
    },
}

impl From<BandStyle> for BandStyleSpec {
    fn from(b: BandStyle) -> Self {
        match b {
            BandStyle::SingleBand {
                band,
                ramp,
                min,
                max,
                interpolate,
            } => BandStyleSpec::SingleBand {
                band,
                ramp: ramp.into(),
                min,
                max,
                interpolate,
            },
            BandStyle::Rgb {
                red,
                green,
                blue,
                alpha,
                levels,
            } => BandStyleSpec::Rgb {
                red,
                green,
                blue,
                alpha,
                levels: levels.into(),
            },
        }
    }
}

impl From<BandStyleSpec> for BandStyle {
    fn from(b: BandStyleSpec) -> Self {
        match b {
            BandStyleSpec::SingleBand {
                band,
                ramp,
                min,
                max,
                interpolate,
            } => BandStyle::SingleBand {
                band,
                ramp: ramp.into(),
                min,
                max,
                interpolate,
            },
            BandStyleSpec::Rgb {
                red,
                green,
                blue,
                alpha,
                levels,
            } => BandStyle::Rgb {
                red,
                green,
                blue,
                alpha,
                levels: levels.into(),
            },
        }
    }
}

/// A raster layer's style.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct RasterStyleSpec {
    pub bands: BandStyleSpec,
    pub resampling: Resampling,
    /// Pixels holding a band's nodata value are transparent.
    pub nodata_transparent: bool,
}

impl From<RasterStyle> for RasterStyleSpec {
    fn from(s: RasterStyle) -> Self {
        let RasterStyle {
            bands,
            resampling,
            nodata_transparent,
        } = s;
        RasterStyleSpec {
            bands: bands.into(),
            resampling: resampling.into(),
            nodata_transparent,
        }
    }
}

impl From<RasterStyleSpec> for RasterStyle {
    fn from(s: RasterStyleSpec) -> Self {
        RasterStyle {
            bands: s.bands.into(),
            resampling: s.resampling.into(),
            nodata_transparent: s.nodata_transparent,
        }
    }
}

/// What GDAL reports about a raster: size, bands and georeferencing.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct RasterInfoSpec {
    pub driver: String,
    pub width: u64,
    pub height: u64,
    pub bands: u32,
    /// The first band's data type (`Byte`, `Float32`, …).
    pub band_type: Option<String>,
    /// GDAL's geotransform `[x0, dx, rx, y0, ry, dy]`.
    pub geo_transform: Option<Vec<f64>>,
    pub crs_wkt: Option<String>,
    /// The band GDAL calls alpha, if any.
    pub alpha_band: Option<u32>,
}

impl From<carto_session::RasterInfo> for RasterInfoSpec {
    fn from(i: carto_session::RasterInfo) -> Self {
        RasterInfoSpec {
            driver: i.driver,
            width: i.width as u64,
            height: i.height as u64,
            bands: i.bands,
            band_type: i.band_type,
            geo_transform: i.geo_transform.map(|g| g.to_vec()),
            crs_wkt: i.crs_wkt,
            alpha_band: i.alpha_band,
        }
    }
}

/// Inspector readout. The sampled envelope is in map coordinates. It
/// cannot establish pixel coverage or the absence of NoData.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct RasterLayerInspection {
    pub info: RasterInfoSpec,
    pub display_crs: String,
    pub sampled_extent: Option<crate::ViewExtent>,
}

/// Validated off-thread without mutating history. The app applies this
/// once on its main actor, together with NSUndoManager registration.
#[derive(uniffi::Object)]
pub struct PreparedRasterStyle {
    prepared: std::sync::Mutex<Option<carto_session::PreparedRasterStyle>>,
}

/// Metadata prepared off-thread, without a project or history mutation.
/// Commit once on the main actor together with native Undo registration.
#[derive(uniffi::Object)]
pub struct PreparedRasterImport {
    prepared: std::sync::Mutex<Option<carto_session::PreparedRasterImport>>,
}

/// An XYZ/TMS raster basemap. URL placeholders are {z}/{x}/{y} or {-y}.
#[derive(Debug, Clone, uniffi::Record)]
pub struct TileLayerSpec {
    pub name: String,
    pub url: String,
    pub min_zoom: u8,
    pub max_zoom: u8,
    pub tile_size: u32,
    pub subdomains: Vec<String>,
    pub attribution: Option<String>,
}

#[uniffi::export]
impl Engine {
    /// Derived-cache location only; NSDocument keeps its database working copy.
    pub fn set_tile_cache_directory(&self, path: Option<String>) -> Result<(), EngineError> {
        self.with(|s| {
            s.set_tile_cache_directory(path.map(std::path::PathBuf::from));
            Ok(())
        })
    }
    pub fn add_tile_layer(&self, spec: TileLayerSpec) -> Result<crate::LayerSummary, EngineError> {
        self.with(|s| {
            s.add_tile_layer(carto_session::TileLayerSpec {
                name: spec.name,
                url: spec.url,
                min_zoom: spec.min_zoom,
                max_zoom: spec.max_zoom,
                tile_size: spec.tile_size,
                subdomains: spec.subdomains,
                attribution: spec.attribution,
            })
            .map(Into::into)
        })
    }

    /// Add a raster layer for a GDAL raster (a path, or an `http(s)://`
    /// URL); one undo step.
    pub fn import_raster(
        &self,
        path: String,
        name: Option<String>,
    ) -> Result<LayerSummary, EngineError> {
        let prepared = self.prepare_raster_import(path)?;
        self.import_prepared_raster(prepared, name)
    }

    /// Opens metadata without locking or mutating this engine.
    pub fn prepare_raster_import(
        &self,
        path: String,
    ) -> Result<std::sync::Arc<PreparedRasterImport>, EngineError> {
        let prepared = carto_session::prepare_raster_import(Path::new(&path))
            .map_err(|e| EngineError::Failed(e.to_string()))?;
        Ok(std::sync::Arc::new(PreparedRasterImport {
            prepared: std::sync::Mutex::new(Some(prepared)),
        }))
    }

    /// Commit once without reading remote metadata. The app calls this
    /// on its main actor and registers Undo before handling another edit.
    pub fn import_prepared_raster(
        &self,
        prepared: std::sync::Arc<PreparedRasterImport>,
        name: Option<String>,
    ) -> Result<LayerSummary, EngineError> {
        let prepared = prepared
            .prepared
            .lock()
            .map_err(|_| EngineError::Failed("raster import preparation lock poisoned".into()))?
            .take()
            .ok_or_else(|| {
                EngineError::Failed("raster import preparation was already used".into())
            })?;
        self.with(|s| {
            s.import_prepared_raster(prepared, name.as_deref())
                .map(Into::into)
        })
    }

    /// Host-only final binding for an asynchronous native editor preparation.
    pub fn import_prepared_raster_native(
        &self,
        admission: std::sync::Arc<crate::NativeEditAdmission>,
        prepared: std::sync::Arc<PreparedRasterImport>,
        name: Option<String>,
    ) -> Result<LayerSummary, EngineError> {
        self.with_native_edit(&admission, |session| {
            let prepared = prepared
                .prepared
                .lock()
                .map_err(|_| {
                    carto_session::SessionError::Other(
                        "raster import preparation lock poisoned".into(),
                    )
                })?
                .take()
                .ok_or_else(|| {
                    carto_session::SessionError::Other(
                        "raster import preparation was already used".into(),
                    )
                })?;
            session
                .import_prepared_raster(prepared, name.as_deref())
                .map(Into::into)
        })
    }

    /// A raster layer's style.
    pub fn raster_style(&self, layer_id: String) -> Result<RasterStyleSpec, EngineError> {
        self.with(|s| s.raster_style(&layer_id).map(Into::into))
    }

    /// Replace a raster layer's style as one undo step; `false` when it is
    /// unchanged.
    pub fn set_raster_style(
        &self,
        layer_id: String,
        style: RasterStyleSpec,
    ) -> Result<bool, EngineError> {
        let prepared = self.prepare_raster_style(layer_id.clone(), style)?;
        self.apply_prepared_raster_style(layer_id, prepared)
    }

    /// Read and validate metadata without holding the engine lock or
    /// changing history. Call off the main actor for remote sources.
    pub fn prepare_raster_style(
        &self,
        layer_id: String,
        style: RasterStyleSpec,
    ) -> Result<std::sync::Arc<PreparedRasterStyle>, EngineError> {
        let source = self.with(|s| s.raster_source_snapshot(&layer_id))?;
        let prepared = source.prepare_style(style.into())?;
        Ok(std::sync::Arc::new(PreparedRasterStyle {
            prepared: std::sync::Mutex::new(Some(prepared)),
        }))
    }

    /// Like prepare_raster_style, but refuse to submit an unverified band
    /// when the inspector loses access to the source during editing.
    pub fn prepare_inspected_raster_style(
        &self,
        layer_id: String,
        style: RasterStyleSpec,
    ) -> Result<std::sync::Arc<PreparedRasterStyle>, EngineError> {
        let source = self.with(|s| s.raster_source_snapshot(&layer_id))?;
        let prepared = source.prepare_inspected_style(style.into())?;
        Ok(std::sync::Arc::new(PreparedRasterStyle {
            prepared: std::sync::Mutex::new(Some(prepared)),
        }))
    }

    /// Ask the next canvas frame to read restored pixels at the same view.
    pub fn retry_raster_render(&self, layer_id: String) -> Result<(), EngineError> {
        self.with(|s| s.retry_raster_render(&layer_id))
    }

    /// Apply a preparation once, without file or network I/O. The app calls
    /// this on its main actor and registers undo before handling more input.
    pub fn apply_prepared_raster_style(
        &self,
        layer_id: String,
        prepared: std::sync::Arc<PreparedRasterStyle>,
    ) -> Result<bool, EngineError> {
        let prepared = prepared
            .prepared
            .lock()
            .map_err(|_| EngineError::Failed("raster preparation lock poisoned".into()))?
            .take()
            .ok_or_else(|| {
                EngineError::Failed("raster style preparation was already applied".into())
            })?;
        self.with(|s| s.apply_prepared_raster_style(&layer_id, prepared))
    }

    /// What GDAL reports about the raster at `path`.
    pub fn raster_info(&self, path: String) -> Result<RasterInfoSpec, EngineError> {
        carto_session::raster_info(Path::new(&path))
            .map(Into::into)
            .map_err(|e| EngineError::Failed(e.to_string()))
    }

    /// What GDAL reports about a raster layer's file, for the inspector's
    /// band popups. Reads the file: call it off the main thread.
    pub fn layer_raster_info(&self, layer_id: String) -> Result<RasterInfoSpec, EngineError> {
        let source = self.with(|s| s.raster_source_snapshot(&layer_id))?;
        source.read_info().map(Into::into).map_err(Into::into)
    }

    /// Snapshot source and display CRS together. Reuse the same sampled
    /// footprint as Zoom to All. Neither GDAL nor PROJ holds the session.
    pub fn layer_raster_inspection(
        &self,
        layer_id: String,
    ) -> Result<RasterLayerInspection, EngineError> {
        let (source, display_crs) =
            self.with(|s| Ok((s.raster_source_snapshot(&layer_id)?, s.crs())))?;
        let info = source.read_info()?;
        let sampled_extent = info.extent_in(&display_crs).map(Into::into);
        Ok(RasterLayerInspection {
            info: info.into(),
            display_crs,
            sampled_extent,
        })
    }

    /// Add a layer for any file: a raster (`carto_session::is_raster_file`)
    /// through `import_raster`, anything else through `import_vector`.
    /// Routing reads no features. One undo step.
    pub fn import_file(
        &self,
        path: String,
        name: Option<String>,
    ) -> Result<LayerSummary, EngineError> {
        self.with(|s| {
            s.import_file(Path::new(&path), name.as_deref())
                .map(Into::into)
        })
    }
}

/// What kind of data a file holds, as `file_kind` tells it apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FileKind {
    Vector,
    Raster,
    /// Neither as GDAL opens it (missing, unreadable, or a format only the
    /// vector importer's DuckDB reads, such as GeoParquet).
    Unknown,
}

impl From<carto_session::FileKind> for FileKind {
    fn from(k: carto_session::FileKind) -> Self {
        match k {
            carto_session::FileKind::Vector => FileKind::Vector,
            carto_session::FileKind::Raster => FileKind::Raster,
            carto_session::FileKind::Unknown => FileKind::Unknown,
        }
    }
}

/// Whether the file at `path` is a raster, a vector file or neither.
#[uniffi::export]
pub fn file_kind(path: String) -> FileKind {
    carto_session::file_kind(Path::new(&path)).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Hold a real HTTP metadata response until another engine read and
    /// mutation finish. This fails deterministically if either call keeps
    /// the session mutex while GDAL waits for the response.
    #[test]
    fn remote_raster_metadata_and_style_validation_release_engine_lock() {
        use std::sync::{
            Arc, Mutex,
            atomic::{AtomicBool, Ordering},
            mpsc,
        };
        use std::time::Duration;
        // How long the handler holds the response and the test waits for
        // the worker or the probe: a hang guard only. The awaited work is
        // microseconds; the property is that the probe finishes while the
        // response is still held, so the hold never timed out (#567).
        const HOLD: Duration = Duration::from_secs(60);

        for edit_style in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let file = dir.path().join("rgb.tif");
            carto_data::raster::test_rasters::write_rgb(&file);
            let bytes = std::fs::read(&file).unwrap();
            let (started_tx, started) = mpsc::channel();
            let (release_tx, release_rx) = mpsc::channel();
            let release_rx = Mutex::new(release_rx);
            let first = AtomicBool::new(true);
            let timed_out = Arc::new(AtomicBool::new(false));
            let gave_up = timed_out.clone();
            let server = carto_testkit::tiles::TileServer::start(move |_| {
                if first.swap(false, Ordering::SeqCst) {
                    started_tx.send(()).unwrap();
                    let elapsed = release_rx.lock().unwrap().recv_timeout(HOLD).is_err();
                    gave_up.store(elapsed, Ordering::SeqCst);
                }
                Some(("image/tiff", bytes.clone()))
            });
            // Release the handler on an assertion failure too, before the
            // test server's Drop joins its thread.
            struct Release(mpsc::Sender<()>);
            impl Drop for Release {
                fn drop(&mut self) {
                    let _ = self.0.send(());
                }
            }
            let release = Release(release_tx);
            let engine = Engine::new();
            let local = file.canonicalize().unwrap().to_string_lossy().into_owned();
            let layer = engine.import_raster(local.clone(), None).unwrap();
            let json = engine.project_json().unwrap();
            let remote = json.replace(&local, &server.url("/cold-raster"));
            assert_ne!(remote, json);
            engine.load_project_json(remote).unwrap();
            let mut style = engine.raster_style(layer.id.clone()).unwrap();
            style.resampling = Resampling::Nearest;
            let worker_engine = engine.clone();
            let worker_id = layer.id.clone();
            let work = std::thread::spawn(move || {
                if edit_style {
                    worker_engine
                        .set_raster_style(worker_id, style)
                        .map(|changed| assert!(changed))
                } else {
                    worker_engine
                        .layer_raster_info(worker_id)
                        .map(|info| assert_eq!(info.bands, 3))
                }
            });
            started
                .recv_timeout(HOLD)
                .expect("metadata read reached HTTP gate");
            let probe_engine = engine.clone();
            let probe_id = layer.id.clone();
            let (finished_tx, finished) = mpsc::channel();
            let probe = std::thread::spawn(move || {
                probe_engine.project_json().unwrap();
                probe_engine.set_layer_visibility(probe_id, false).unwrap();
                finished_tx.send(()).unwrap();
            });
            let responsive = finished.recv_timeout(HOLD + Duration::from_secs(5));
            drop(release);
            probe.join().unwrap();
            work.join().unwrap().unwrap();
            // A held lock lets the probe finish only after the handler gave
            // up, so both must hold: the probe finished and the hold did not
            // time out.
            assert!(
                responsive.is_ok() && !timed_out.load(Ordering::SeqCst),
                "engine lock held during metadata HTTP (style edit: {edit_style})"
            );
            assert!(!engine.list_layers()[0].visible);
            if edit_style {
                assert_eq!(
                    engine.raster_style(layer.id.clone()).unwrap().resampling,
                    Resampling::Nearest
                );
                engine.undo().unwrap();
                assert_eq!(
                    engine.raster_style(layer.id).unwrap().resampling,
                    Resampling::Bilinear
                );
                assert!(
                    !engine.list_layers()[0].visible,
                    "style undo leaves the concurrent edit intact"
                );
            }
        }
    }

    #[test]
    fn prepared_style_changes_history_only_when_applied_and_is_single_use() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("rgb.tif");
        carto_data::raster::test_rasters::write_rgb(&file);
        let engine = Engine::new();
        let layer = engine
            .import_raster(file.to_string_lossy().into_owned(), None)
            .unwrap();
        let before = engine.project_json().unwrap();
        let mut style = engine.raster_style(layer.id.clone()).unwrap();
        style.resampling = Resampling::Nearest;
        let prepared = engine
            .prepare_raster_style(layer.id.clone(), style.clone())
            .unwrap();
        assert_eq!(engine.project_json().unwrap(), before);
        assert!(
            engine
                .apply_prepared_raster_style(layer.id.clone(), prepared.clone())
                .unwrap()
        );
        assert!(
            engine
                .apply_prepared_raster_style(layer.id.clone(), prepared)
                .unwrap_err()
                .to_string()
                .contains("already applied")
        );
        assert_eq!(engine.raster_style(layer.id.clone()).unwrap(), style);
        engine.undo().unwrap();
        assert_eq!(
            crate::content_json(&engine.project_json().unwrap()),
            crate::content_json(&before)
        );
        engine.redo().unwrap();
        assert_eq!(engine.raster_style(layer.id).unwrap(), style);
    }

    /// Every record converts both ways without loss, and the engine imports,
    /// reads, sets and undoes a raster style through them.
    #[test]
    fn raster_styles_round_trip_through_the_records() {
        let styles = [
            RasterStyle::default(),
            RasterStyle::default_for(4, Some(4)),
            RasterStyle {
                bands: BandStyle::SingleBand {
                    band: 2,
                    ramp: CoreRampSpec::Stops(vec![
                        (0.0, carto_session::Color::BLACK),
                        (10.0, carto_session::Color::rgba(1, 2, 3, 4)),
                    ]),
                    min: Some(-1.0),
                    max: None,
                    interpolate: false,
                },
                resampling: CoreResampling::Cubic,
                nodata_transparent: false,
            },
        ];
        for style in styles {
            let record = RasterStyleSpec::from(style.clone());
            assert_eq!(RasterStyle::from(record), style);
        }

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("rgb.tif");
        carto_data::raster::test_rasters::write_rgb(&path);
        let path = path.to_string_lossy().into_owned();
        let info = Engine::new().raster_info(path.clone()).unwrap();
        assert_eq!((info.width, info.height, info.bands), (64, 64, 3));
        assert_eq!(info.band_type.as_deref(), Some("Byte"));
        assert_eq!(info.geo_transform.unwrap().len(), 6);

        let engine = Engine::new();
        let layer = engine.import_raster(path, None).unwrap();
        assert_eq!(layer.kind, "raster");
        let mut style = engine.raster_style(layer.id.clone()).unwrap();
        let BandStyleSpec::Rgb { levels, .. } = &mut style.bands else {
            panic!("{style:?}");
        };
        levels.gamma = 2.2;
        assert!(
            engine
                .set_raster_style(layer.id.clone(), style.clone())
                .unwrap()
        );
        assert_eq!(engine.raster_style(layer.id.clone()).unwrap(), style);
        engine.undo().unwrap();
        assert_ne!(engine.raster_style(layer.id.clone()).unwrap(), style);
        style.bands = BandStyleSpec::SingleBand {
            band: 9,
            ramp: RampSpec::Named {
                name: "viridis".into(),
            },
            min: None,
            max: None,
            interpolate: true,
        };
        assert!(engine.set_raster_style(layer.id, style).is_err());
        assert!(engine.raster_info("/nonexistent.tif".into()).is_err());
    }

    /// `file_kind` and `import_file` route a raster to the raster importer;
    /// `layer_raster_info` reads the layer's bands.
    #[test]
    fn tile_source_records_forward_validation_attribution_and_undo() {
        let engine = Engine::new();
        let spec = TileLayerSpec {
            name: "Basemap".into(),
            url: "https://example.test/{z}/{x}/{y}.png".into(),
            min_zoom: 0,
            max_zoom: 19,
            tile_size: 256,
            subdomains: vec![],
            attribution: Some("© fixture".into()),
        };
        let layer = engine.add_tile_layer(spec.clone()).unwrap();
        assert_eq!(layer.kind, "raster");
        assert_eq!(layer.attribution, spec.attribution);
        engine.undo().unwrap();
        assert!(engine.list_layers().is_empty());
        engine.redo().unwrap();
        assert_eq!(engine.list_layers().len(), 1);
        let mut invalid = spec;
        invalid.max_zoom = 23;
        assert!(engine.add_tile_layer(invalid).is_err());
        assert_eq!(engine.list_layers().len(), 1);
    }

    #[test]
    fn import_file_routes_a_raster() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("rgb.tif");
        carto_data::raster::test_rasters::write_rgb(&path);
        let path = path.to_string_lossy().into_owned();
        assert_eq!(file_kind(path.clone()), FileKind::Raster);
        assert_eq!(file_kind("/nonexistent.tif".into()), FileKind::Unknown);

        let engine = Engine::new();
        let layer = engine.import_file(path, None).unwrap();
        assert_eq!(layer.kind, "raster");
        let report = engine.layer_raster_inspection(layer.id.clone()).unwrap();
        assert_eq!(report.display_crs, engine.crs());
        let extent = report.sampled_extent.unwrap();
        assert!(extent.min_x < extent.max_x && extent.min_y < extent.max_y);
        assert_eq!(
            report.info,
            engine.layer_raster_info(layer.id.clone()).unwrap()
        );
        assert_eq!(report.info.bands, 3);
        std::fs::remove_file(dir.path().join("rgb.tif")).unwrap();
        let revision = engine.revision();
        assert!(engine.layer_raster_inspection(layer.id.clone()).is_err());
        let style = engine.raster_style(layer.id.clone()).unwrap();
        assert!(
            engine
                .prepare_inspected_raster_style(layer.id.clone(), style.clone())
                .is_err()
        );
        // Unchanged programmatic, offline preparation still works.
        assert!(engine.prepare_raster_style(layer.id.clone(), style).is_ok());
        engine.retry_raster_render(layer.id).unwrap();
        assert_eq!(engine.revision(), revision);
        assert!(engine.layer_raster_info("nope".into()).is_err());
    }
}
