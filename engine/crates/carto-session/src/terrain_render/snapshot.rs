//! Immutable terrain execution boundary shared with export. Capture/publication
//! are metadata-only Session operations; preparation, queries and reads are
//! worker operations. A published snapshot is independent of document lifetime.
use super::{invalid, session_error, snapshot_bytes, warp};
use crate::{
    DataVersion, Session,
    terrain::TerrainReadGuard,
    terrain_assets::{PreparedTerrainSources, TerrainAssetStore, TerrainSourceCheck},
    terrain_execution::compile_prepared_document,
    terrain_masks::describe_terrain_masks,
};
use carto_core::{
    Crs, LayerId, LayerKind, Project,
    display_list::ImagePixels,
    terrain::{
        GridWindow, ProcessingGrid, ResolvedHorizontalOperation, TerrainDocument, TerrainOperation,
        TerrainQuality,
    },
};
use carto_data::{
    Database, DatabaseReadSnapshot,
    terrain::{
        NativeElevationProvider, TerrainDisplayTransform,
        vector_masks::{
            PreparedVectorMasks, VectorMaskRequest, prepare_vector_masks,
            prepare_vector_masks_in_snapshot,
        },
    },
};
use carto_render::terrain_scene::TerrainOutputGrid;
use carto_terrain::{
    TerrainMemoryReservation, TerrainReadControl, TerrainReadError,
    executor::{CompiledTerrainPlan, TerrainExecution, TerrainExecutor},
};

type Result<T> = std::result::Result<T, TerrainReadError>;
// Retained map CRS and a copied bounded display-operation descriptor, including
// transient source-check/pipeline clones. The native display adapter separately
// admits its own parser/context and grid resources before preparing this copy.
const DISPLAY_METADATA_BYTES: u64 = 2 * 1024 * 1024;

// Count borrowed dependency metadata before describe_terrain_masks clones its
// request strings. Counting inactive definitions too is conservative and avoids
// allocating a second graph traversal merely to admit the first traversal.
pub(super) fn request_metadata_bound(project: &Project, document: &TerrainDocument) -> Result<u64> {
    struct Count(u64);
    impl std::io::Write for Count {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0 = self
                .0
                .checked_add(bytes.len() as u64)
                .filter(|n| *n <= 16 * 1024 * 1024)
                .ok_or_else(|| std::io::Error::other("terrain mask metadata exceeds 16 MiB"))?;
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut count = Count(0);
    for node in &document.pipeline.nodes {
        if let TerrainOperation::VectorMaskV1 { layer, filter } = &node.operation
            && let Some(layer) = project.layer(*layer)
        {
            serde_json::to_writer(&mut count, &(&layer.kind, filter))
                .map_err(|e| invalid(e.to_string()))?;
        }
    }
    count
        .0
        .checked_mul(8)
        .ok_or_else(|| invalid("terrain mask metadata size overflow"))
}

/// Canvas reads may include an accepted live gesture; export always captures
/// committed document state, independently of the quality used to evaluate it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerrainRenderCapturePolicy {
    Effective,
    Durable,
}

struct ModelProof {
    instance: u64,
    alive: TerrainReadGuard,
    layer: LayerId,
    durable: TerrainDocument,
    effective: TerrainDocument,
    policy: TerrainRenderCapturePolicy,
    map_crs: Crs,
    requests: Vec<VectorMaskRequest>,
    data: Option<DataVersion>,
}

/// No database handle or native resource is opened while capturing. The control
/// supplied here governs preparation and its final publication, not subsequent
/// execution of an already published immutable snapshot.
pub struct TerrainRenderCapture {
    proof: ModelProof,
    store: TerrainAssetStore,
    quality: TerrainQuality,
    control: TerrainReadControl,
    metadata: TerrainMemoryReservation,
}

/// Prepared sources, masks and exact operation selections awaiting a short
/// Session publication proof. No numeric result can escape through this type.
pub struct PreparedTerrainRenderCandidate {
    capture: TerrainRenderCapture,
    sources: PreparedTerrainSources,
    masks: PreparedVectorMasks,
    artwork: crate::terrain::retouch::PreparedTerrainArtwork,
    plan: CompiledTerrainPlan,
    display_operation: ResolvedHorizontalOperation,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerrainRenderPublication {
    Ready,
    RevalidateDependencies,
}

/// A changed global data epoch requires a fresh selected-geometry fingerprint,
/// not unconditional invalidation or acceptance of a possibly mixed snapshot.
pub struct TerrainRenderRevalidation {
    candidate: PreparedTerrainRenderCandidate,
    data: Option<DataVersion>,
}

/// Immutable model and prepared-resource leases. There is no Session reference,
/// document-alive guard, database connection, or native handle in this value.
/// Native reads rebind and verify the recorded source identities for each call.
pub struct ImmutableTerrainRender {
    document: TerrainDocument,
    map_crs: Crs,
    quality: TerrainQuality,
    sources: PreparedTerrainSources,
    masks: PreparedVectorMasks,
    artwork: crate::terrain::retouch::PreparedTerrainArtwork,
    plan: CompiledTerrainPlan,
    display_operation: ResolvedHorizontalOperation,
    // The original ledger owns retained preparation allocations even when a
    // later export supplies a different cancellation token/working ledger.
    _lifetime_control: TerrainReadControl,
    _metadata: TerrainMemoryReservation,
}

pub struct ImmutableTerrainImage {
    pub pixels: ImagePixels,
    pub stats: warp::WarpStats,
}

/// Native handles are worker-local and retained across a bounded sequence of
/// output tiles. The immutable descriptor owns managed source/mask leases; the
/// provider verifies pinned revisions at open and never reselects dependencies.
pub struct TerrainRenderWorker {
    snapshot: ImmutableTerrainRender,
    provider: NativeElevationProvider,
    transform: TerrainDisplayTransform,
    control: TerrainReadControl,
}

impl TerrainRenderWorker {
    pub fn render(
        &mut self,
        executor: &mut TerrainExecutor,
        output: TerrainOutputGrid,
    ) -> Result<ImmutableTerrainImage> {
        self.render_with_limits(executor, output, warp::WarpLimits::default())
    }
    pub fn render_with_limits(
        &mut self,
        executor: &mut TerrainExecutor,
        output: TerrainOutputGrid,
        limits: warp::WarpLimits,
    ) -> Result<ImmutableTerrainImage> {
        let mut work = carto_terrain::retouch::RetouchWork::new(
            carto_data::terrain::retouch::DEFAULT_RETOUCH_WORK,
        );
        self.render_with_retouch_work(executor, output, limits, &mut work)
    }

    /// Export supplies one counter for every layer/tile, including retries.
    /// Resources retain their immutable file leases; only this worker's control
    /// governs replay cancellation after the document has closed.
    pub(crate) fn render_with_retouch_work(
        &mut self,
        executor: &mut TerrainExecutor,
        output: TerrainOutputGrid,
        limits: warp::WarpLimits,
        work: &mut carto_terrain::retouch::RetouchWork,
    ) -> Result<ImmutableTerrainImage> {
        self.control.check_cancelled()?;
        self.provider.check_sources()?;
        let mut retouch = self.snapshot.artwork.resources.open_with_work(work);
        let image = warp::render_resources_with_limits(
            &self.snapshot.plan,
            &mut self.provider,
            &mut self.snapshot.masks,
            &mut retouch,
            executor,
            &self.transform,
            output,
            &self.control,
            limits,
        )?;
        self.provider.check_sources()?;
        Ok(ImmutableTerrainImage {
            pixels: image.pixels,
            stats: image.stats,
        })
    }
}

fn version(session: &Session, requests: &[VectorMaskRequest]) -> Result<Option<DataVersion>> {
    if requests.is_empty() {
        return Ok(None);
    }
    let db = session
        .db
        .as_ref()
        .ok_or_else(|| invalid("terrain vector masks require the project database"))?;
    Ok(Some(DataVersion {
        database_id: db.id(),
        revision: session.data_revision,
    }))
}

fn database_for(
    database: Option<&Database>,
    expected: Option<DataVersion>,
) -> Result<Option<&Database>> {
    match expected {
        None => Ok(None),
        Some(expected) => {
            let database = database
                .ok_or_else(|| invalid("terrain vector masks require a worker database"))?;
            if database.id() != expected.database_id {
                return Err(invalid(
                    "terrain worker database differs from the captured document",
                ));
            }
            Ok(Some(database))
        }
    }
}

impl Session {
    /// Short metadata capture under the engine lock. The caller supplies a
    /// worker connection later; this function does not clone/open a database.
    pub fn capture_terrain_render(
        &self,
        id: &str,
        quality: TerrainQuality,
        control: &TerrainReadControl,
    ) -> Result<TerrainRenderCapture> {
        self.capture_terrain_render_with_policy(
            id,
            quality,
            TerrainRenderCapturePolicy::Effective,
            control,
        )
    }

    pub fn capture_terrain_render_with_policy(
        &self,
        id: &str,
        quality: TerrainQuality,
        policy: TerrainRenderCapturePolicy,
        control: &TerrainReadControl,
    ) -> Result<TerrainRenderCapture> {
        control.check_cancelled()?;
        let alive = self.terrain_read_guard().map_err(session_error)?;
        let layer = self.existing_layer(id).map_err(session_error)?;
        let LayerKind::Terrain { document: durable } = &self
            .project
            .layer(layer)
            .ok_or_else(|| invalid("terrain layer disappeared"))?
            .kind
        else {
            return Err(invalid("layer is not terrain"));
        };
        let effective = match policy {
            TerrainRenderCapturePolicy::Effective => self.terrain_render_document(layer, durable),
            TerrainRenderCapturePolicy::Durable => durable,
        };
        let request_bytes = request_metadata_bound(&self.project, effective)?;
        let base_bytes = snapshot_bytes(effective, durable, &[])?
            .checked_add(DISPLAY_METADATA_BYTES)
            .and_then(|n| n.checked_add(request_bytes))
            .ok_or_else(|| invalid("terrain snapshot metadata overflow"))?;
        let metadata = control.reserve_bytes(base_bytes)?;
        let requests = describe_terrain_masks(&self.project, effective).map_err(session_error)?;
        let total = snapshot_bytes(effective, durable, &requests)?
            .checked_add(DISPLAY_METADATA_BYTES)
            .ok_or_else(|| invalid("terrain snapshot metadata overflow"))?;
        // The first lease covers traversal/request allocation; reserve the full
        // retained bound before cloning model/source descriptors.
        if total > metadata.bytes() {
            // Do not release the admission lease while request strings remain
            // allocated. An underestimated bound fails closed before cloning.
            return Err(TerrainReadError::BudgetExceeded {
                requested: total,
                available: metadata.bytes(),
            });
        }
        let data = version(self, &requests)?;
        if let Crs::Proj { definition } = &self.project.crs
            && definition.len() > 65_536
        {
            return Err(invalid("terrain map CRS exceeds 64 KiB"));
        }
        Ok(TerrainRenderCapture {
            proof: ModelProof {
                instance: self.terrain_instance(),
                alive,
                layer,
                durable: durable.clone(),
                effective: effective.clone(),
                policy,
                map_crs: self.project.crs.clone(),
                requests,
                data,
            },
            store: match policy {
                TerrainRenderCapturePolicy::Effective => self.terrain_render_assets(layer, durable),
                TerrainRenderCapturePolicy::Durable => self.terrain_assets.clone(),
            },
            quality,
            control: control.clone(),
            metadata,
        })
    }

    fn check_terrain_render_model(&self, p: &PreparedTerrainRenderCandidate) -> Result<()> {
        p.capture.check()?;
        self.terrain_read_guard().map_err(session_error)?;
        let proof = &p.capture.proof;
        if self.terrain_instance() != proof.instance || self.project.crs != proof.map_crs {
            return Err(invalid(
                "terrain rendering belongs to a changed document or map CRS",
            ));
        }
        let Some(layer) = self.project.layer(proof.layer) else {
            return Err(invalid("captured terrain layer was removed"));
        };
        let LayerKind::Terrain { document } = &layer.kind else {
            return Err(invalid("captured layer is no longer terrain"));
        };
        let current = match proof.policy {
            TerrainRenderCapturePolicy::Effective => {
                self.terrain_render_document(proof.layer, document)
            }
            TerrainRenderCapturePolicy::Durable => document,
        };
        if document != &proof.durable
            || current != &proof.effective
            || describe_terrain_masks(&self.project, &proof.effective).map_err(session_error)?
                != proof.requests
        {
            return Err(invalid(
                "terrain rendering dependencies changed during preparation",
            ));
        }
        Ok(())
    }

    /// Keep the engine lock through `finish_terrain_render`. A Ready answer is
    /// not a reusable permit: finish repeats this short metadata proof.
    pub fn terrain_render_publication(
        &self,
        p: &PreparedTerrainRenderCandidate,
    ) -> Result<TerrainRenderPublication> {
        self.check_terrain_render_model(p)?;
        Ok(
            if version(self, &p.capture.proof.requests)? == p.capture.proof.data {
                TerrainRenderPublication::Ready
            } else {
                TerrainRenderPublication::RevalidateDependencies
            },
        )
    }

    pub fn capture_terrain_render_revalidation(
        &self,
        candidate: PreparedTerrainRenderCandidate,
    ) -> Result<TerrainRenderRevalidation> {
        self.check_terrain_render_model(&candidate)?;
        let data = version(self, &candidate.capture.proof.requests)?;
        Ok(TerrainRenderRevalidation { candidate, data })
    }

    pub fn finish_terrain_render(
        &self,
        candidate: PreparedTerrainRenderCandidate,
    ) -> Result<ImmutableTerrainRender> {
        if self.terrain_render_publication(&candidate)? != TerrainRenderPublication::Ready {
            return Err(invalid(
                "map data changed during terrain preparation; revalidate dependencies",
            ));
        }
        let TerrainRenderCapture {
            proof,
            quality,
            control,
            metadata,
            ..
        } = candidate.capture;
        Ok(ImmutableTerrainRender {
            document: proof.effective,
            map_crs: proof.map_crs,
            quality,
            sources: candidate.sources,
            masks: candidate.masks,
            artwork: candidate.artwork,
            plan: candidate.plan,
            display_operation: candidate.display_operation,
            _lifetime_control: control,
            _metadata: metadata,
        })
    }
}

impl TerrainRenderCapture {
    fn check(&self) -> Result<()> {
        self.control.check_cancelled()?;
        self.proof.alive.check().map_err(session_error)
    }

    fn check_control(&self, control: &TerrainReadControl) -> Result<()> {
        if !self.control.same_job(control) {
            return Err(invalid(
                "terrain capture and preparation must share one job control",
            ));
        }
        self.check()
    }

    /// Worker-only, bounded I/O. The supplied connection must belong to the
    /// captured database; its epoch is checked again at final publication.
    /// Capture, preparation and revalidation share a job control. Only the
    /// published immutable value accepts an independent execution control.
    pub fn prepare(
        self,
        database: Option<&Database>,
        control: &TerrainReadControl,
    ) -> Result<PreparedTerrainRenderCandidate> {
        self.prepare_with_masks(
            database,
            control,
            |requests, grid, control| match database {
                Some(database) => prepare_vector_masks(database, requests, grid, control),
                None => Ok(PreparedVectorMasks::default()),
            },
        )
    }

    /// Export preparation shares the typed transaction owner with overlay
    /// capture. Ordinary terrain preparation continues to own its transaction.
    pub(crate) fn prepare_in_snapshot(
        self,
        snapshot: Option<&DatabaseReadSnapshot>,
        control: &TerrainReadControl,
    ) -> Result<PreparedTerrainRenderCandidate> {
        self.prepare_with_masks(
            snapshot.map(DatabaseReadSnapshot::database),
            control,
            |requests, grid, control| match snapshot {
                Some(snapshot) => {
                    prepare_vector_masks_in_snapshot(snapshot, requests, grid, control)
                }
                None => Ok(PreparedVectorMasks::default()),
            },
        )
    }

    fn prepare_with_masks(
        self,
        database: Option<&Database>,
        control: &TerrainReadControl,
        prepare_masks: impl FnOnce(
            Vec<VectorMaskRequest>,
            ProcessingGrid,
            &TerrainReadControl,
        ) -> Result<PreparedVectorMasks>,
    ) -> Result<PreparedTerrainRenderCandidate> {
        self.check_control(control)?;
        let lease = self.proof.alive.register(control).map_err(session_error)?;
        database_for(database, self.proof.data)?;
        let _scratch = control.reserve_bytes(self.metadata.bytes())?;
        let sources = TerrainSourceCheck::new(self.proof.effective.clone(), self.store.clone())
            .prepare(control)
            .map_err(session_error)?;
        let plan =
            compile_prepared_document(&sources.sources, &self.proof.effective, self.quality)?;
        let artwork =
            crate::terrain::retouch::prepare_artwork(&self.proof.effective, &self.store, control)
                .map_err(session_error)?;
        let masks = prepare_masks(self.proof.requests.clone(), plan.grid().clone(), control)?;
        let display = TerrainDisplayTransform::prepare(plan.grid(), &self.proof.map_crs, control)?;
        let display_operation = display.operation().clone();
        self.check()?;
        lease.check().map_err(session_error)?;
        control.check_cancelled()?;
        Ok(PreparedTerrainRenderCandidate {
            capture: self,
            sources,
            masks,
            artwork,
            plan,
            display_operation,
        })
    }
}

impl TerrainRenderRevalidation {
    /// Recompute only selected mask dependencies, preserving original sources,
    /// staged geometry and execution identity when unrelated tables changed.
    pub fn verify(
        mut self,
        database: Option<&Database>,
        control: &TerrainReadControl,
    ) -> Result<PreparedTerrainRenderCandidate> {
        self.candidate.capture.check_control(control)?;
        let lease = self
            .candidate
            .capture
            .proof
            .alive
            .register(control)
            .map_err(session_error)?;
        let database = database_for(database, self.data)?;
        let _scratch = control.reserve_bytes(self.candidate.capture.metadata.bytes())?;
        let current = match database {
            Some(database) => prepare_vector_masks(
                database,
                self.candidate.capture.proof.requests.clone(),
                self.candidate.plan.grid().clone(),
                control,
            )?,
            None => PreparedVectorMasks::default(),
        };
        if current.masks.len() != self.candidate.masks.masks.len()
            || current
                .masks
                .iter()
                .zip(&self.candidate.masks.masks)
                .any(|(a, b)| a.request() != b.request() || a.fingerprint() != b.fingerprint())
        {
            return Err(TerrainReadError::SourceChanged(
                "a selected vector mask changed; prepare terrain rendering again".into(),
            ));
        }
        self.candidate.capture.check()?;
        lease.check().map_err(session_error)?;
        control.check_cancelled()?;
        self.candidate.capture.proof.data = self.data;
        Ok(self.candidate)
    }
}

impl ImmutableTerrainRender {
    /// Opens one verified context for the export worker, independently of the
    /// preparation token and document lifetime. This avoids reopening/hash work
    /// for every output strip while retaining exact captured operation choices.
    pub fn into_worker(self, control: &TerrainReadControl) -> Result<TerrainRenderWorker> {
        control.check_cancelled()?;
        let transform =
            TerrainDisplayTransform::open(self.plan.grid(), &self.display_operation, control)?;
        let provider = NativeElevationProvider::open(&self.sources.sources, control)?;
        Ok(TerrainRenderWorker {
            snapshot: self,
            provider,
            transform,
            control: control.clone(),
        })
    }
    pub fn document(&self) -> &TerrainDocument {
        &self.document
    }
    pub fn map_crs(&self) -> &Crs {
        &self.map_crs
    }
    pub fn quality(&self) -> TerrainQuality {
        self.quality
    }
    pub fn plan(&self) -> &CompiledTerrainPlan {
        &self.plan
    }
    pub fn display_operation(&self) -> &ResolvedHorizontalOperation {
        &self.display_operation
    }

    /// Independent export/job cancellation only. Every native open verifies and
    /// rebinds the recorded source identities; it never selects fresh sources.
    pub fn read_window(
        &mut self,
        executor: &mut TerrainExecutor,
        window: GridWindow,
        control: &TerrainReadControl,
    ) -> Result<TerrainExecution> {
        control.check_cancelled()?;
        let mut provider = NativeElevationProvider::open(&self.sources.sources, control)?;
        let mut retouch = self
            .artwork
            .resources
            .open(carto_data::terrain::retouch::DEFAULT_RETOUCH_WORK);
        executor.execute_window_with_resources(
            &self.plan,
            &mut provider,
            &mut self.masks,
            &mut retouch,
            window,
            control,
        )
    }

    /// Uses the exact shared canvas resampler and pinned display operation.
    /// Export layout, output-file policy and total-job caps belong to the caller.
    pub fn render(
        &mut self,
        executor: &mut TerrainExecutor,
        output: TerrainOutputGrid,
        control: &TerrainReadControl,
    ) -> Result<ImmutableTerrainImage> {
        control.check_cancelled()?;
        let transform =
            TerrainDisplayTransform::open(self.plan.grid(), &self.display_operation, control)?;
        let mut provider = NativeElevationProvider::open(&self.sources.sources, control)?;
        let mut retouch = self
            .artwork
            .resources
            .open(carto_data::terrain::retouch::DEFAULT_RETOUCH_WORK);
        let image = warp::render_with_resources(
            &self.plan,
            &mut provider,
            &mut self.masks,
            &mut retouch,
            executor,
            &transform,
            output,
            control,
        )?;
        Ok(ImmutableTerrainImage {
            pixels: image.pixels,
            stats: image.stats,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{TerrainSourceOwnership, terrain::*};
    use carto_core::{Layer, VectorSource, VectorStyle};
    use carto_terrain::executor::Backend;
    use gdal::{DriverManager, raster::Buffer, spatial_ref::SpatialRef};

    fn control() -> TerrainReadControl {
        TerrainReadControl::new(128 * 1024 * 1024).unwrap()
    }

    fn setup(ownership: TerrainSourceOwnership) -> (tempfile::TempDir, Session, String) {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("dem.tif");
        let mut dataset = DriverManager::get_driver_by_name("GTiff")
            .unwrap()
            .create_with_band_type::<f32, _>(&path, 16, 16, 1)
            .unwrap();
        dataset
            .set_spatial_ref(&SpatialRef::from_epsg(3857).unwrap())
            .unwrap();
        dataset
            .set_geo_transform(&[0., 1., 0., 16., 0., -1.])
            .unwrap();
        dataset
            .rasterband(1)
            .unwrap()
            .write((0, 0), (16, 16), &mut Buffer::new((16, 16), vec![1.; 256]))
            .unwrap();
        dataset.close().unwrap();
        let mut session = Session::new("immutable terrain");
        session.project.crs = Crs::Epsg { code: 3857 };
        let mut source = TerrainSourceRequest::linked(path.to_str().unwrap());
        source.vertical_unit = Some(VerticalUnit::Metres);
        let import = TerrainImportSpec {
            sources: vec![source],
            ownership,
            processing: TerrainGridRequest::SourceExtent {
                crs: Crs::Epsg { code: 3857 },
                resolution_m: 1.,
            },
            preprocessing: initial_preprocessing(),
            map_scale_denominator: 25_000.,
            pipeline: None,
            parent: None,
            index: None,
        };
        let prepared = session
            .snapshot_terrain_import(import, control())
            .unwrap()
            .prepare()
            .unwrap();
        let layer = session
            .commit_terrain_import(prepared, "relief")
            .unwrap()
            .id;
        (directory, session, layer)
    }

    fn add_mask(session: &mut Session, terrain: &str) {
        let database = Database::open_in_memory().unwrap();
        database.execute_batch("CREATE TABLE lakes(keep BOOLEAN,geom GEOMETRY('EPSG:3857')); INSERT INTO lakes VALUES(true,ST_GeomFromText('POLYGON((1 1,8 1,8 8,1 8,1 1))')); CREATE TABLE other(value INTEGER); INSERT INTO other VALUES(1);").unwrap();
        session.data.set(database.try_clone().unwrap());
        session.db = Some(database);
        let layer = Layer::new(
            "lakes",
            LayerKind::Vector {
                source: VectorSource::Table {
                    table: "lakes".into(),
                    geometry_column: "geom".into(),
                    crs: Crs::Epsg { code: 3857 },
                    derived: None,
                },
                style: VectorStyle::default(),
                label_overrides: Default::default(),
            },
        );
        let layer_id = layer.id;
        session.project.layers.push(layer);
        let mut pipeline = session.terrain_document(terrain).unwrap().pipeline;
        let shade = pipeline.nodes[0].id;
        let color = pipeline.nodes[1].id;
        let mask = TerrainNodeId::new();
        let flatten = TerrainNodeId::new();
        pipeline.nodes.push(TerrainNode {
            id: mask,
            enabled: true,
            bypass: None,
            operation: TerrainOperation::VectorMaskV1 {
                layer: layer_id,
                filter: Some("keep".into()),
            },
        });
        pipeline.nodes.push(TerrainNode {
            id: flatten,
            enabled: true,
            bypass: None,
            operation: TerrainOperation::FlattenShadeV1 {
                shade: TerrainInput::Node { id: shade },
                mask: TerrainInput::Node { id: mask },
            },
        });
        pipeline
            .nodes
            .iter_mut()
            .find(|node| node.id == color)
            .unwrap()
            .operation = TerrainOperation::ShadeToColorV1 {
            shade: TerrainInput::Node { id: flatten },
        };
        session.set_terrain_pipeline(terrain, pipeline).unwrap();
    }

    fn prepared(
        session: &Session,
        layer: &str,
        c: &TerrainReadControl,
    ) -> PreparedTerrainRenderCandidate {
        session
            .capture_terrain_render(layer, TerrainQuality::Final, c)
            .unwrap()
            .prepare(session.db.as_ref(), c)
            .unwrap()
    }

    #[test]
    fn capture_is_metadata_only_and_worker_database_identity_is_explicit() {
        fn send<T: Send>() {}
        send::<TerrainRenderCapture>();
        send::<PreparedTerrainRenderCandidate>();
        send::<ImmutableTerrainRender>();
        let (directory, session, layer) = setup(TerrainSourceOwnership::Linked);
        std::fs::remove_file(directory.path().join("dem.tif")).unwrap();
        let c = control();
        let capture = session
            .capture_terrain_render(&layer, TerrainQuality::Final, &c)
            .unwrap();
        assert!(capture.prepare(None, &c).is_err());
        assert_eq!(c.used_bytes(), 0);
        let (_directory, mut session, layer) = setup(TerrainSourceOwnership::ManagedCopy);
        add_mask(&mut session, &layer);
        let foreign = Database::open_in_memory().unwrap();
        let capture = session
            .capture_terrain_render(&layer, TerrainQuality::Final, &c)
            .unwrap();
        assert!(matches!(
            capture.prepare(Some(&foreign), &c),
            Err(TerrainReadError::InvalidConfiguration(_))
        ));
        assert_eq!(c.used_bytes(), 0);
        let too_small = TerrainReadControl::new(1).unwrap();
        assert!(matches!(
            session.capture_terrain_render(&layer, TerrainQuality::Final, &too_small),
            Err(TerrainReadError::BudgetExceeded { .. })
        ));
        assert_eq!(too_small.used_bytes(), 0);
    }

    #[test]
    fn publication_rejects_close_model_crs_and_cancel_without_history_mutation() {
        for mode in 0..5 {
            let (_directory, mut session, layer) = setup(TerrainSourceOwnership::ManagedCopy);
            let c = control();
            let candidate = prepared(&session, &layer, &c);
            match mode {
                0 => session.close_terrain_authoring(),
                1 => {
                    session
                        .set_terrain_settings(
                            &layer,
                            TerrainSettings {
                                map_scale_denominator: 50_000.,
                            },
                        )
                        .unwrap();
                }
                2 => session.project.crs = Crs::Epsg { code: 8857 },
                3 => c.cancel(),
                _ => {
                    session
                        .load_project_json(
                            &carto_core::Project::new("replacement").to_json().unwrap(),
                        )
                        .unwrap();
                }
            }
            let before = session.project_json().unwrap();
            let undo = session.undo_label().map(str::to_owned);
            assert!(session.finish_terrain_render(candidate).is_err());
            assert_eq!(session.project_json().unwrap(), before);
            assert_eq!(session.undo_label(), undo.as_deref());
            assert_eq!(c.used_bytes(), 0);
        }
    }

    #[test]
    fn global_data_epochs_revalidate_only_selected_fingerprints_and_recheck_before_finish() {
        let (_directory, mut session, layer) = setup(TerrainSourceOwnership::ManagedCopy);
        add_mask(&mut session, &layer);
        let c = control();
        let candidate = prepared(&session, &layer, &c);
        let original = candidate.masks.masks[0].fingerprint();
        session
            .db
            .as_ref()
            .unwrap()
            .execute_batch("UPDATE other SET value=2")
            .unwrap();
        session.invalidate_data();
        assert_eq!(
            session.terrain_render_publication(&candidate).unwrap(),
            TerrainRenderPublication::RevalidateDependencies
        );
        let candidate = session
            .capture_terrain_render_revalidation(candidate)
            .unwrap()
            .verify(session.db.as_ref(), &c)
            .unwrap();
        assert_eq!(candidate.masks.masks[0].fingerprint(), original);
        assert_eq!(
            session.terrain_render_publication(&candidate).unwrap(),
            TerrainRenderPublication::Ready
        );
        // The first Ready result is not a permit to publish after another edit.
        session
            .db
            .as_ref()
            .unwrap()
            .execute_batch("UPDATE lakes SET keep=false")
            .unwrap();
        session.invalidate_data();
        assert_eq!(
            session.terrain_render_publication(&candidate).unwrap(),
            TerrainRenderPublication::RevalidateDependencies
        );
        assert!(matches!(
            session
                .capture_terrain_render_revalidation(candidate)
                .unwrap()
                .verify(session.db.as_ref(), &c),
            Err(TerrainReadError::SourceChanged(_))
        ));
        assert_eq!(c.used_bytes(), 0);
    }

    #[test]
    fn published_snapshot_survives_close_old_token_and_database_edits_but_obeys_export_cancel() {
        let (directory, mut session, layer) = setup(TerrainSourceOwnership::ManagedCopy);
        add_mask(&mut session, &layer);
        let c = control();
        let candidate = prepared(&session, &layer, &c);
        let identity = candidate.plan.identity();
        let fingerprint = candidate.masks.masks[0].fingerprint();
        let mut frozen = session.finish_terrain_render(candidate).unwrap();
        let worker = control();
        let mut executor = TerrainExecutor::new(Backend::Cpu, 0);
        let window = GridWindow {
            x: 3,
            y: 3,
            width: 4,
            height: 4,
        };
        let before = frozen.read_window(&mut executor, window, &worker).unwrap();
        session
            .db
            .as_ref()
            .unwrap()
            .execute_batch("DELETE FROM lakes")
            .unwrap();
        session.invalidate_data();
        std::fs::remove_file(directory.path().join("dem.tif")).unwrap();
        session.close_terrain_authoring();
        drop(session);
        c.cancel();
        let after = frozen.read_window(&mut executor, window, &worker).unwrap();
        assert_eq!(before.tile.values, after.tile.values);
        assert_eq!(before.tile.valid, after.tile.valid);
        assert_eq!(before.tile.filled, after.tile.filled);
        assert_eq!(frozen.plan().identity(), identity);
        assert_eq!(frozen.masks.masks[0].fingerprint(), fingerprint);
        assert_eq!(frozen.quality(), TerrainQuality::Final);
        let image = frozen
            .render(
                &mut executor,
                TerrainOutputGrid {
                    width: 2,
                    height: 2,
                    origin: [3., 13.],
                    step: [1.; 2],
                    offset: [0, 0],
                    dest: [0., 0., 2., 2.],
                },
                &worker,
            )
            .unwrap();
        assert_eq!(image.pixels.len(), 16);
        drop(image);
        worker.cancel();
        assert!(matches!(
            frozen.read_window(&mut executor, window, &worker),
            Err(TerrainReadError::Cancelled)
        ));
        drop(before);
        drop(after);
        drop(executor);
        drop(frozen);
        assert_eq!(c.used_bytes(), 0);
        assert_eq!(worker.used_bytes(), 0);
    }

    #[test]
    fn published_linked_identity_is_rechecked_even_if_numeric_windows_were_cached() {
        let (directory, session, layer) = setup(TerrainSourceOwnership::Linked);
        let c = control();
        let mut frozen = session
            .finish_terrain_render(prepared(&session, &layer, &c))
            .unwrap();
        let mut executor = TerrainExecutor::new(Backend::Cpu, 1 << 20);
        let window = GridWindow {
            x: 3,
            y: 3,
            width: 4,
            height: 4,
        };
        drop(frozen.read_window(&mut executor, window, &c).unwrap());
        std::fs::write(directory.path().join("dem.tif"), b"changed source").unwrap();
        assert!(frozen.read_window(&mut executor, window, &c).is_err());
        drop(executor);
        drop(frozen);
        assert_eq!(c.used_bytes(), 0);
    }
}
