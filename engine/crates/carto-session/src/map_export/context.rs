//! Coordinate provenance for long-lived native export sheets. This proof is
//! document metadata; All adds a worker-observed raster georeferencing proof.
//! It does not claim an atomic snapshot of ordinary raster pixel bytes.
use super::{MapExportCapture, MapExportControl, MapExportOptions};
use crate::{DataVersion, Session, SessionError};
use carto_core::{Bbox, Layer, LayerKind, VectorSource};
use serde::Serialize;
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MapExportExtentMode {
    CurrentView,
    AllLayers,
    Custom,
}

/// Opaque, fixed-size context. Bounds provenance deliberately omits styles,
/// terrain pipelines/presets and map scale so accepting a valid draft is safe.
#[derive(Debug, Clone)]
pub struct MapExportCoordinateContext {
    instance: u64,
    crs: [u8; 32],
    bounds: [u8; 32],
    data: Option<DataVersion>,
    view: Bbox,
    raster_bounds: Option<[u8; 32]>,
    all_extent: Option<Bbox>,
}
impl MapExportCoordinateContext {
    pub(crate) fn verify_raster_bounds(
        &self,
        project: &carto_core::Project,
        control: Option<&carto_terrain::TerrainReadControl>,
    ) -> Result<(), SessionError> {
        if let Some(expected) = self.raster_bounds
            && raster_bounds(project, control)? != expected
        {
            return Err(reopen("Raster bounds changed during export preparation"));
        }
        Ok(())
    }

    pub fn view_extent(&self) -> Bbox {
        self.view
    }
}

struct MetadataHash {
    digest: Sha256,
    bytes: usize,
    layers: usize,
}
impl std::io::Write for MetadataHash {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.bytes = self
            .bytes
            .checked_add(bytes.len())
            .filter(|n| *n <= 16 << 20)
            .ok_or_else(|| std::io::Error::other("export coordinate metadata exceeds 16 MiB"))?;
        self.digest.update(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
impl MetadataHash {
    fn new() -> Self {
        Self {
            digest: Sha256::new(),
            bytes: 0,
            layers: 0,
        }
    }
    fn add(&mut self, value: &impl Serialize) -> Result<(), SessionError> {
        serde_json::to_writer(self, value).map_err(|e| SessionError::Other(e.to_string()))
    }
    fn layers(&mut self, layers: &[Layer], depth: usize) -> Result<(), SessionError> {
        if depth > 64 {
            return Err(SessionError::Other(
                "export layer nesting exceeds 64".into(),
            ));
        }
        for layer in layers {
            self.layers += 1;
            if self.layers > 4096 {
                return Err(SessionError::Other(
                    "export coordinate context exceeds 4096 layers".into(),
                ));
            }
            match &layer.kind {
                LayerKind::Group { children } => self.layers(children, depth + 1)?,
                LayerKind::Terrain { document } => {
                    self.add(&(
                        "terrain",
                        layer.id,
                        document.processing.as_ref().map(|p| &p.grid),
                        &document.sources,
                    ))?;
                }
                LayerKind::Vector {
                    source:
                        VectorSource::Table {
                            table,
                            geometry_column,
                            crs,
                            ..
                        },
                    ..
                } => {
                    self.add(&("table", layer.id, table, geometry_column, crs))?;
                }
                LayerKind::Raster { source, .. } => self.add(&("raster", layer.id, source))?,
                // data_bounds ignores non-table vectors. A later transition to
                // a table contributes a new identity and invalidates the proof.
                LayerKind::Vector { .. } => (),
            }
        }
        Ok(())
    }
}

fn reopen(reason: &str) -> SessionError {
    SessionError::Other(format!("{reason}; reopen Export to choose the extent"))
}

impl Session {
    /// No SQL, source reads, CRS resolution or large retained allocations.
    pub fn map_export_coordinate_context(
        &self,
    ) -> Result<MapExportCoordinateContext, SessionError> {
        let mut crs = MetadataHash::new();
        crs.add(&self.project.crs)?;
        let mut bounds = MetadataHash::new();
        bounds.layers(&self.project.layers, 0)?;
        Ok(MapExportCoordinateContext {
            instance: self.terrain_instance(),
            crs: crs.digest.finalize().into(),
            bounds: bounds.digest.finalize().into(),
            data: self.db.as_ref().map(|db| DataVersion {
                database_id: db.id(),
                revision: self.data_revision,
            }),
            view: self.project.view.extent,
            raster_bounds: None,
            all_extent: None,
        })
    }

    /// Current View follows current coordinates, but never a replacement
    /// document loaded into the same Engine while a sheet remains alive.
    pub fn refresh_map_export_coordinate_context(
        &self,
        opening: &MapExportCoordinateContext,
    ) -> Result<MapExportCoordinateContext, SessionError> {
        self.terrain_read_guard()?.check()?;
        let current = self.map_export_coordinate_context()?;
        if current.instance != opening.instance {
            return Err(reopen("The export document was replaced"));
        }
        Ok(current)
    }

    /// Validate and return the exact requested coordinates. Current View uses
    /// a freshly obtained context; All/Custom use the opening context. Call in
    /// the same critical section as capture, not as an earlier UI-only check.
    pub fn validate_map_export_extent(
        &self,
        context: &MapExportCoordinateContext,
        mode: MapExportExtentMode,
        explicit: Option<Bbox>,
    ) -> Result<Bbox, SessionError> {
        self.check_map_export_context(context, mode)?;
        let extent = match mode {
            MapExportExtentMode::CurrentView => {
                if explicit.is_some_and(|e| e != context.view) {
                    return Err(reopen("The displayed export view is stale"));
                }
                context.view
            }
            MapExportExtentMode::AllLayers => {
                if context.raster_bounds.is_some() && explicit != context.all_extent {
                    return Err(reopen("All coordinates do not match their measured bounds"));
                }
                explicit.ok_or_else(|| reopen("No export extent is available"))?
            }
            MapExportExtentMode::Custom => {
                explicit.ok_or_else(|| reopen("No export extent is available"))?
            }
        };
        if !extent.is_valid() {
            return Err(reopen("The export extent is invalid"));
        }
        Ok(extent)
    }

    fn check_map_export_context(
        &self,
        context: &MapExportCoordinateContext,
        mode: MapExportExtentMode,
    ) -> Result<(), SessionError> {
        self.terrain_read_guard()?.check()?;
        let now = self.map_export_coordinate_context()?;
        if now.instance != context.instance {
            return Err(reopen("The export document was replaced"));
        }
        if now.crs != context.crs {
            return Err(reopen("The map projection changed"));
        }
        match mode {
            MapExportExtentMode::CurrentView if now.view != context.view => {
                return Err(reopen("The current view changed before export capture"));
            }
            MapExportExtentMode::AllLayers
                if now.bounds != context.bounds || now.data != context.data =>
            {
                return Err(reopen("The layer bounds or data changed"));
            }
            _ => (),
        }
        Ok(())
    }

    /// Short metadata capture, including an owned read-transaction capability.
    /// Geometry SQL and raster opening happen only in BoundsCapture::prepare.
    pub fn capture_map_export_all_layers_bounds(
        &self,
        context: &MapExportCoordinateContext,
        control: &MapExportControl,
    ) -> Result<MapExportBoundsCapture, SessionError> {
        self.check_map_export_context(context, MapExportExtentMode::AllLayers)?;
        let metadata = control
            .terrain()
            .reserve_bytes(super::capture::model_bytes(&self.project)?)?;
        Ok(MapExportBoundsCapture {
            project: self.project.clone(),
            database: self
                .db
                .as_ref()
                .map(|db| db.capture_read_snapshot())
                .transpose()?,
            alive: self.terrain_read_guard()?,
            context: context.clone(),
            control: control.clone(),
            _metadata: metadata,
        })
    }

    pub fn finish_map_export_all_layers_bounds(
        &self,
        value: MapExportAllLayersBounds,
    ) -> Result<MapExportAllLayersBounds, SessionError> {
        self.check_map_export_context(&value.context, MapExportExtentMode::AllLayers)?;
        if value.extent != value.context.all_extent {
            return Err(reopen("All coordinates do not match their measured bounds"));
        }
        Ok(value)
    }

    #[cfg(test)]
    fn map_export_all_layers_bounds(
        &self,
        context: &MapExportCoordinateContext,
    ) -> Result<MapExportAllLayersBounds, SessionError> {
        let control = MapExportControl::new()?;
        let value = self
            .capture_map_export_all_layers_bounds(context, &control)?
            .prepare()?;
        self.finish_map_export_all_layers_bounds(value)
    }

    /// Capture only metadata under the Session lock. The returned proof opens
    /// ordinary raster metadata on the worker, before and after legacy scene
    /// preparation; final publication still checks the current context.
    pub fn capture_map_export_bounds_verification(
        &self,
        context: &MapExportCoordinateContext,
        control: &MapExportControl,
    ) -> Result<MapExportBoundsVerification, SessionError> {
        self.check_map_export_context(context, MapExportExtentMode::AllLayers)?;
        if context.raster_bounds.is_none() {
            return Err(reopen("All layer bounds have not been measured"));
        }
        let metadata = control
            .terrain()
            .reserve_bytes(super::capture::model_bytes(&self.project)?)?;
        Ok(MapExportBoundsVerification {
            project: self.project.clone(),
            alive: self.terrain_read_guard()?,
            context: context.clone(),
            control: control.clone(),
            _metadata: metadata,
        })
    }

    pub(crate) fn capture_map_export_with_context_unrecorded(
        &self,
        mut options: MapExportOptions,
        control: &MapExportControl,
        context: &MapExportCoordinateContext,
        mode: MapExportExtentMode,
    ) -> Result<MapExportCapture, SessionError> {
        options.extent = Some(self.validate_map_export_extent(context, mode, options.extent)?);
        if mode == MapExportExtentMode::AllLayers && context.raster_bounds.is_none() {
            return Err(reopen("All layer bounds have not been measured"));
        }
        let mut capture = self.capture_map_export_unrecorded(options, control)?;
        if mode == MapExportExtentMode::AllLayers {
            capture.bounds_context = Some(context.clone());
        }
        Ok(capture)
    }

    pub fn capture_map_export_with_context(
        &self,
        mut options: MapExportOptions,
        context: &MapExportCoordinateContext,
        mode: MapExportExtentMode,
        control: &MapExportControl,
    ) -> Result<MapExportCapture, SessionError> {
        options.extent = Some(self.validate_map_export_extent(context, mode, options.extent)?);
        if mode == MapExportExtentMode::AllLayers && context.raster_bounds.is_none() {
            return Err(reopen("All layer bounds have not been measured"));
        }
        let mut capture = self.capture_map_export(options, control)?;
        if mode == MapExportExtentMode::AllLayers {
            capture.bounds_context = Some(context.clone());
        }
        Ok(capture)
    }
}

/// Paired extent and proof, acquired together on a worker. Native callers must
/// not attach a newer context to coordinates computed by an older lookup.
pub struct MapExportAllLayersBounds {
    pub context: MapExportCoordinateContext,
    pub extent: Option<Bbox>,
}

/// Owned, leased source metadata for off-lock external bounds checks. This
/// deliberately has no Session/Database reference and does not acquire SQL.
pub struct MapExportBoundsVerification {
    project: carto_core::Project,
    alive: crate::terrain::TerrainReadGuard,
    context: MapExportCoordinateContext,
    control: MapExportControl,
    _metadata: carto_terrain::TerrainMemoryReservation,
}
impl MapExportBoundsVerification {
    pub fn verify(&self) -> Result<(), SessionError> {
        let read = self.control.terrain();
        read.check_cancelled()?;
        let guard = self.alive.register(read)?;
        self.context
            .verify_raster_bounds(&self.project, Some(read))?;
        read.check_cancelled()?;
        guard.check()
    }
}

pub struct MapExportBoundsCapture {
    project: carto_core::Project,
    database: Option<carto_data::DatabaseReadCapture>,
    alive: crate::terrain::TerrainReadGuard,
    context: MapExportCoordinateContext,
    control: MapExportControl,
    _metadata: carto_terrain::TerrainMemoryReservation,
}
impl MapExportBoundsCapture {
    /// All slow work runs off the Engine/Session mutex. The same private DB
    /// snapshot serves all table bounds; final metadata validation rejects an
    /// intervening project/data edit before handing these coordinates to UI.
    ///
    /// A cancel before or during any snapshot statement (the extent aggregate
    /// of `Session::project_data_bounds` included) returns
    /// `SessionError::Terrain(TerrainReadError::Cancelled)` (#532).
    pub fn prepare(self) -> Result<MapExportAllLayersBounds, SessionError> {
        let control = self.control.clone();
        control.cancelled_or(self.prepare_unrecorded())
    }

    fn prepare_unrecorded(mut self) -> Result<MapExportAllLayersBounds, SessionError> {
        let read = self.control.terrain();
        read.check_cancelled()?;
        let guard = self.alive.register(read)?;
        let _lease = self
            .database
            .as_ref()
            .map(|_| self.control.register())
            .transpose()?;
        // Re-arming interrupt for the life of the snapshot, armed before its
        // first statement.
        let snapshot = self
            .database
            .take()
            .map(|db| db.prepare_cancellable(read, "map-export-bounds-cancel"))
            .transpose()?;
        let before = raster_bounds(&self.project, Some(read))?;
        let extent = Session::project_data_bounds(
            &self.project,
            snapshot
                .as_ref()
                .map(carto_data::DatabaseReadSnapshot::database),
            &self.project.crs.to_auth_string(),
        )?
        .map(|b| b.padded(0.05));
        read.check_cancelled()?;
        if raster_bounds(&self.project, Some(read))? != before {
            return Err(reopen("Raster bounds changed while measuring All layers"));
        }
        if let Some(snapshot) = &snapshot {
            snapshot.validate()?;
        }
        drop(snapshot);
        guard.check()?;
        self.context.raster_bounds = Some(before);
        self.context.all_extent = extent;
        Ok(MapExportAllLayersBounds {
            context: self.context,
            extent,
        })
    }
}

// Source dimensions/affine/CRS are exactly the external inputs of data_bounds.
// Reopen instead of consulting render caches, including GDAL sidecar metadata.
// Pixel changes with identical bounds are not coordinate changes. A resource
// that cannot be inspected is refused rather than silently omitted from All.
fn raster_bounds(
    project: &carto_core::Project,
    control: Option<&carto_terrain::TerrainReadControl>,
) -> Result<[u8; 32], SessionError> {
    fn walk(
        layers: &[Layer],
        depth: usize,
        hash: &mut MetadataHash,
        control: Option<&carto_terrain::TerrainReadControl>,
    ) -> Result<(), SessionError> {
        if depth > 64 {
            return Err(reopen("Raster layer nesting exceeds 64"));
        }
        for layer in layers {
            if let Some(control) = control {
                control.check_cancelled()?;
            }
            hash.layers += 1;
            if hash.layers > 4096 {
                return Err(reopen("All bounds exceed 4096 layers"));
            }
            match &layer.kind {
                LayerKind::Group { children } => walk(children, depth + 1, hash, control)?,
                LayerKind::Raster { source, .. } => {
                    if let Some(path) = carto_data::xyz::raster_file_path(source, None) {
                        let reader = carto_data::RasterReader::open(&path).map_err(|_| {
                            reopen("Raster bounds cannot be verified; use a readable source")
                        })?;
                        let info = reader.info();
                        hash.add(&(
                            layer.id,
                            path,
                            info.width,
                            info.height,
                            info.geo_transform,
                            &info.crs_wkt,
                        ))?;
                    }
                }
                _ => (),
            }
        }
        Ok(())
    }
    let mut hash = MetadataHash::new();
    walk(&project.layers, 0, &mut hash, control)?;
    Ok(hash.digest.finalize().into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ExportSize, RasterFormat, TerrainSourceOwnership, terrain::TerrainSettings};
    use carto_core::{Crs, RasterSource, RasterStyle};
    use carto_terrain::TerrainReadControl;

    fn options(extent: Bbox) -> MapExportOptions {
        MapExportOptions {
            size: ExportSize::Pixels {
                width: 32,
                height: 32,
                dpi: 72.,
            },
            extent: Some(extent),
            format: super::super::MapExportFormat::Raster {
                format: RasterFormat::Png,
                bits: 8,
                background: None,
                world_file: false,
            },
            terrain_layer: None,
        }
    }
    fn control() -> MapExportControl {
        MapExportControl::from_terrain(TerrainReadControl::new(128 << 20).unwrap())
    }

    #[test]
    fn current_view_context_matches_exact_layout_and_rejects_intervening_change() {
        let mut session = Session::new("context");
        let old = session.map_export_coordinate_context().unwrap();
        let extent = Bbox::new(10., 20., 110., 70.);
        session.set_view_extent(extent).unwrap();
        assert!(
            session
                .capture_map_export_with_context(
                    options(old.view_extent()),
                    &old,
                    MapExportExtentMode::CurrentView,
                    &control()
                )
                .is_err()
        );
        let current = session.map_export_coordinate_context().unwrap();
        let options = options(current.view_extent());
        let expected =
            super::super::ExportLayout::new(options.size, current.view_extent()).unwrap();
        let prepared = session
            .capture_map_export_with_context(
                options,
                &current,
                MapExportExtentMode::CurrentView,
                &control(),
            )
            .unwrap()
            .prepare()
            .unwrap();
        let job = session.finish_map_export(prepared).unwrap();
        assert_eq!(job.layout().extent, expected.extent);
        assert_eq!(job.layout().pixel_size(), expected.pixel_size());
        assert_eq!(session.view_extent(), extent);
    }

    #[test]
    fn custom_and_all_refuse_wrong_session_crs_and_only_relevant_metadata_changes() {
        let (_dir, mut session, id) =
            super::super::tests::setup(TerrainSourceOwnership::ManagedCopy);
        let opening = session.map_export_coordinate_context().unwrap();
        let all = session.map_export_all_layers_bounds(&opening).unwrap();
        let extent = all.extent.unwrap();
        assert!(
            session
                .validate_map_export_extent(
                    &all.context,
                    MapExportExtentMode::AllLayers,
                    Some(Bbox::new(0., 0., 2., 2.))
                )
                .is_err(),
            "a proof cannot be attached to other coordinates"
        );
        // Actual accepted command, not a direct test mutation of the settings.
        session
            .set_terrain_settings(
                &id,
                TerrainSettings {
                    map_scale_denominator: 50_000.,
                },
            )
            .unwrap();
        session.set_layer_opacity(&id, 0.5).unwrap();
        let mut pipeline = session.terrain_document(&id).unwrap().pipeline;
        let carto_core::terrain::TerrainOperation::Classic { z_factor, .. } =
            &mut pipeline.nodes[0].operation
        else {
            panic!("initial Classic")
        };
        *z_factor = 2.;
        session.set_terrain_pipeline(&id, pipeline).unwrap();
        let token = session.begin_terrain_edit(&id).unwrap();
        session
            .preview_terrain_settings(
                token,
                TerrainSettings {
                    map_scale_denominator: 75_000.,
                },
            )
            .unwrap();
        session.commit_terrain_edit(token).unwrap();
        session
            .capture_map_export_with_context(
                options(extent),
                &all.context,
                MapExportExtentMode::AllLayers,
                &control(),
            )
            .unwrap();
        session
            .validate_map_export_extent(&opening, MapExportExtentMode::Custom, Some(extent))
            .unwrap();
        assert!(
            Session::new("different document")
                .validate_map_export_extent(&opening, MapExportExtentMode::Custom, Some(extent))
                .is_err()
        );
        let LayerKind::Terrain { document } = &mut session.project.layers[0].kind else {
            panic!("terrain")
        };
        document.processing.as_mut().unwrap().grid.width += 1;
        assert!(
            session
                .validate_map_export_extent(
                    &all.context,
                    MapExportExtentMode::AllLayers,
                    Some(extent)
                )
                .is_err()
        );
        session
            .validate_map_export_extent(&opening, MapExportExtentMode::Custom, Some(extent))
            .unwrap();
        session.project.crs = Crs::Epsg { code: 2056 };
        for mode in [MapExportExtentMode::AllLayers, MapExportExtentMode::Custom] {
            let error = session
                .validate_map_export_extent(&opening, mode, Some(extent))
                .unwrap_err()
                .to_string();
            assert!(error.contains("projection changed") && error.contains("reopen Export"));
        }
    }

    #[test]
    fn all_context_requires_its_paired_lookup_and_rejects_database_epoch_change() {
        let mut session = Session::new("data");
        session.db = Some(carto_data::Database::open_in_memory().unwrap());
        let opening = session.map_export_coordinate_context().unwrap();
        let extent = Bbox::new(0., 0., 1., 1.);
        assert!(
            session
                .capture_map_export_with_context(
                    options(extent),
                    &opening,
                    MapExportExtentMode::AllLayers,
                    &control()
                )
                .is_err()
        );
        let all = session.map_export_all_layers_bounds(&opening).unwrap();
        session.data_revision += 1;
        assert!(
            session
                .validate_map_export_extent(
                    &all.context,
                    MapExportExtentMode::AllLayers,
                    Some(extent)
                )
                .is_err()
        );
        session
            .validate_map_export_extent(&opening, MapExportExtentMode::Custom, Some(extent))
            .unwrap();
        assert!(
            session.map_export_all_layers_bounds(&opening).is_err(),
            "never pair new data with old extent context"
        );
    }

    #[test]
    fn all_worker_result_checks_current_metadata_and_releases_cancelled_snapshot() {
        let mut session = Session::new("paired bounds");
        let context = session.map_export_coordinate_context().unwrap();
        let control = control();
        let capture = session
            .capture_map_export_all_layers_bounds(&context, &control)
            .unwrap();
        assert!(control.terrain().used_bytes() > 0);
        let prepared = capture.prepare().unwrap();
        assert_eq!(control.terrain().used_bytes(), 0);
        session.project.crs = Crs::Epsg { code: 2056 };
        assert!(
            session
                .finish_map_export_all_layers_bounds(prepared)
                .is_err(),
            "old bounds never acquire new CRS proof"
        );
        let context = session.map_export_coordinate_context().unwrap();
        let capture = session
            .capture_map_export_all_layers_bounds(&context, &control)
            .unwrap();
        control.cancel();
        assert!(capture.prepare().is_err());
        assert_eq!(control.terrain().used_bytes(), 0);
        assert!(
            Session::new("other")
                .refresh_map_export_coordinate_context(&context)
                .is_err()
        );
    }

    fn raster_session(path: &std::path::Path) -> Session {
        let mut session = Session::new("raster");
        session.project.layers.push(Layer::new(
            "Raster",
            LayerKind::Raster {
                source: RasterSource::File {
                    path: path.into(),
                    managed: None,
                },
                style: RasterStyle::default(),
            },
        ));
        session
    }
    fn write_raster(path: &std::path::Path, x: f64) {
        let mut dataset = gdal::DriverManager::get_driver_by_name("GTiff")
            .unwrap()
            .create_with_band_type::<u8, _>(path, 4, 4, 1)
            .unwrap();
        dataset
            .set_geo_transform(&[x, 1., 0., 4., 0., -1.])
            .unwrap();
        dataset
            .set_spatial_ref(&gdal::spatial_ref::SpatialRef::from_epsg(3857).unwrap())
            .unwrap();
        dataset.close().unwrap();
    }

    #[test]
    fn raster_all_bounds_refuse_same_path_change_before_prepare_without_touching_outputs() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("source.tif");
        write_raster(&path, 0.);
        let session = raster_session(&path);
        let opening = session.map_export_coordinate_context().unwrap();
        let all = session.map_export_all_layers_bounds(&opening).unwrap();
        let capture = session
            .capture_map_export_with_context(
                options(all.extent.unwrap()),
                &all.context,
                MapExportExtentMode::AllLayers,
                &control(),
            )
            .unwrap();
        // Same descriptor, new affine transform: metadata-only context remains
        // equal, but the off-main resource proof must refuse before rendering.
        write_raster(&path, 1000.);
        let output = directory.path().join("old.png");
        std::fs::write(&output, b"existing output").unwrap();
        let error = capture.prepare().err().unwrap().to_string();
        assert!(error.contains("Raster bounds changed"), "{error}");
        assert_eq!(std::fs::read(output).unwrap(), b"existing output");
        assert!(
            session
                .capture_map_export_bounds_verification(&all.context, &control())
                .unwrap()
                .verify()
                .is_err()
        );
        let fresh = session.map_export_all_layers_bounds(&opening).unwrap();
        assert!(fresh.extent.unwrap().min_x > 900.);
    }

    #[test]
    fn coordinate_context_never_opens_missing_raster_and_all_refuses_unverifiable_bounds() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("missing.tif");
        let session = raster_session(&path);
        let context = session.map_export_coordinate_context().unwrap();
        assert!(!path.exists());
        let error = session
            .map_export_all_layers_bounds(&context)
            .err()
            .unwrap()
            .to_string();
        assert!(error.contains("cannot be verified") && error.contains("reopen Export"));
        write_raster(&path, 0.);
        session.map_export_all_layers_bounds(&context).unwrap();
    }

    #[test]
    fn legacy_bounds_verification_is_owned_leased_and_has_no_io_during_capture() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<MapExportBoundsVerification>();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("raster.tif");
        write_raster(&path, 0.);
        let session = raster_session(&path);
        let context = session.map_export_coordinate_context().unwrap();
        let all = session.map_export_all_layers_bounds(&context).unwrap();
        let control = control();
        std::fs::remove_file(&path).unwrap();
        let captured = session
            .capture_map_export_bounds_verification(&all.context, &control)
            .unwrap();
        assert!(control.terrain().used_bytes() > 0);
        assert!(
            captured
                .verify()
                .unwrap_err()
                .to_string()
                .contains("cannot be verified")
        );
        write_raster(&path, 0.);
        captured.verify().unwrap();
        control.cancel();
        assert!(captured.verify().is_err());
        drop(captured);
        assert_eq!(control.terrain().used_bytes(), 0);
    }
}
