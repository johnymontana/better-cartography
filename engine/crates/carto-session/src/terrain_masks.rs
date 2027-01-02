//! Mask dependency preparation and publication proofs. Heavy work never holds
//! the session mutex. Global data versions detect races, not cache identities.
use crate::{
    DataVersion, JobId, JobKind, JobRequest, JobSpec, JobTicket, Session, SessionError, Started,
};
use carto_core::{LayerId, LayerKind, VectorSource, terrain::*};
use carto_data::{
    Database,
    terrain::vector_masks::{PreparedVectorMasks, VectorMaskRequest, prepare_vector_masks},
};
use carto_terrain::TerrainReadControl;
use serde::Serialize;
use std::collections::BTreeSet;
fn error(e: impl std::fmt::Display) -> SessionError {
    SessionError::Other(e.to_string())
}

#[derive(Debug, Clone, Serialize)]
pub struct TerrainMaskMetadata {
    pub node: TerrainNodeId,
    pub algorithm: String,
    pub vector_layer: Option<LayerId>,
    pub filter: Option<String>,
    pub diagnostic: Option<String>,
}
#[derive(Debug, Clone, Serialize)]
pub struct TerrainMaskDependency {
    pub layer: LayerId,
    pub filter: Option<String>,
    pub sha256: String,
    pub features: u64,
    pub staged_bytes: u64,
}
/// No mutation: `prepare` owns an independent read connection and immutable model.
pub struct TerrainMaskSnapshot {
    alive: crate::terrain::TerrainReadGuard,
    instance: u64,
    layer: LayerId,
    document: TerrainDocument,
    requests: Vec<VectorMaskRequest>,
    db: Option<Database>,
    version: Option<DataVersion>,
}
pub struct PreparedTerrainMasks {
    alive: crate::terrain::TerrainReadGuard,
    instance: u64,
    layer: LayerId,
    document: TerrainDocument,
    requests: Vec<VectorMaskRequest>,
    version: Option<DataVersion>,
    inputs: PreparedVectorMasks,
}
impl PreparedTerrainMasks {
    pub fn inputs(&self) -> &PreparedVectorMasks {
        &self.inputs
    }
    pub fn inputs_mut(&mut self) -> &mut PreparedVectorMasks {
        &mut self.inputs
    }
    pub fn dependencies(&self) -> Vec<TerrainMaskDependency> {
        self.inputs
            .masks
            .iter()
            .map(|m| TerrainMaskDependency {
                layer: m.request().layer,
                filter: m.request().filter.clone(),
                sha256: m.fingerprint().iter().map(|v| format!("{v:02x}")).collect(),
                features: m.features,
                staged_bytes: m.staged_bytes,
            })
            .collect()
    }
}
impl TerrainMaskSnapshot {
    pub fn prepare(
        self,
        control: &TerrainReadControl,
    ) -> Result<PreparedTerrainMasks, SessionError> {
        self.alive.check()?;
        control.check_cancelled().map_err(error)?;
        let grid = self
            .document
            .processing
            .as_ref()
            .ok_or_else(|| error("mask preparation requires a terrain processing grid"))?
            .grid
            .clone();
        let inputs = if self.requests.is_empty() {
            PreparedVectorMasks::default()
        } else {
            let db = self
                .db
                .as_ref()
                .ok_or_else(|| error("vector masks require the project database"))?;
            prepare_vector_masks(db, self.requests.clone(), grid, control).map_err(error)?
        };
        self.alive.check()?;
        control.check_cancelled().map_err(error)?;
        Ok(PreparedTerrainMasks {
            alive: self.alive,
            instance: self.instance,
            layer: self.layer,
            document: self.document,
            requests: self.requests,
            version: self.version,
            inputs,
        })
    }
}
/// A data edit during preparation is not proof that this mask changed. Compare
/// only referenced selected geometry/filter fingerprints on a fresh worker snapshot.
pub struct TerrainMaskRevalidation {
    previous: PreparedTerrainMasks,
    snapshot: TerrainMaskSnapshot,
}
impl TerrainMaskRevalidation {
    pub fn verify(
        self,
        control: &TerrainReadControl,
    ) -> Result<PreparedTerrainMasks, SessionError> {
        let current = self.snapshot.prepare(control)?;
        if self.previous.inputs.masks.len() != current.inputs.masks.len()
            || self
                .previous
                .inputs
                .masks
                .iter()
                .zip(&current.inputs.masks)
                .any(|(a, b)| a.fingerprint() != b.fingerprint())
        {
            return Err(error(
                "a referenced vector mask dependency changed; prepare the terrain again",
            ));
        }
        let mut previous = self.previous;
        previous.version = current.version;
        Ok(previous)
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerrainMaskPublication {
    Ready,
    RevalidateDependencies,
}
fn mask_nodes(document: &TerrainDocument) -> impl Iterator<Item = &TerrainNode> {
    document
        .pipeline
        .nodes
        .iter()
        .filter(|n| n.operation.output_type() == TerrainValueType::Mask)
}
pub(crate) fn request(
    project: &carto_core::Project,
    layer: LayerId,
    filter: Option<String>,
) -> Result<VectorMaskRequest, SessionError> {
    let l = project.layer(layer).ok_or_else(|| {
        error(format!(
            "vector mask references missing layer {layer}; restore it or choose another source"
        ))
    })?;
    let LayerKind::Vector {
        source:
            VectorSource::Table {
                table,
                geometry_column,
                crs,
                ..
            },
        ..
    } = &l.kind
    else {
        return Err(error(format!(
            "vector mask source {layer} must be an imported project polygon table"
        )));
    };
    Ok(VectorMaskRequest {
        layer,
        table: table.clone(),
        geometry_column: geometry_column.clone(),
        source_crs: crs.clone(),
        filter,
    })
}
/// Pure model capture shared by previews and immutable mask snapshots. No
/// connection cloning, extension loading, source reads or hashing happens here.
pub(crate) fn describe_terrain_masks(
    project: &carto_core::Project,
    document: &TerrainDocument,
) -> Result<Vec<VectorMaskRequest>, SessionError> {
    let mut requests = Vec::new();
    let mut active = BTreeSet::new();
    let mut pending = vec![document.pipeline.output];
    while let Some(input) = pending.pop() {
        if let TerrainInput::Node { id } = input {
            if !active.insert(id) {
                continue;
            }
            let node = document
                .pipeline
                .nodes
                .iter()
                .find(|n| n.id == id)
                .ok_or_else(|| error("mask graph references a missing node"))?;
            if node.enabled {
                pending.extend(node.operation.typed_inputs().into_iter().map(|(i, _)| i));
            } else if let Some(bypass) = node.bypass {
                pending.push(bypass);
            }
        }
    }
    // Disabled vector definitions are still diagnosed by metadata, but do not
    // acquire an external source that the active graph bypasses.
    for n in &document.pipeline.nodes {
        if n.enabled
            && active.contains(&n.id)
            && let TerrainOperation::VectorMaskV1 { layer, filter } = &n.operation
        {
            let r = request(project, *layer, filter.clone())?;
            if !requests.contains(&r) {
                requests.push(r);
            }
        }
    }
    Ok(requests)
}
impl Session {
    pub fn terrain_mask_metadata(
        &self,
        id: &str,
    ) -> Result<Vec<TerrainMaskMetadata>, SessionError> {
        let d = self.terrain_document(id)?;
        Ok(mask_nodes(&d)
            .map(|n| {
                let (layer, filter, diagnostic) =
                    if let TerrainOperation::VectorMaskV1 { layer, filter } = &n.operation {
                        (
                            Some(*layer),
                            filter.clone(),
                            request(&self.project, *layer, filter.clone())
                                .err()
                                .map(|e| e.to_string()),
                        )
                    } else {
                        (None, None, None)
                    };
                TerrainMaskMetadata {
                    node: n.id,
                    algorithm: n.operation.algorithm_id().into(),
                    vector_layer: layer,
                    filter,
                    diagnostic,
                }
            })
            .collect())
    }
    pub(crate) fn mask_version(&self) -> Option<DataVersion> {
        self.db.as_ref().map(|db| DataVersion {
            database_id: db.id(),
            revision: self.data_revision,
        })
    }
    pub fn snapshot_terrain_masks(&self, id: &str) -> Result<TerrainMaskSnapshot, SessionError> {
        let alive = self.terrain_read_guard()?;
        let layer = self.existing_layer(id)?;
        let document = self.terrain_document(id)?;
        document
            .validate_storage()
            .map_err(|e| error(format!("invalid terrain: {e:?}")))?;
        let requests = describe_terrain_masks(&self.project, &document)?;
        let (db, version) = if requests.is_empty() {
            (None, None)
        } else {
            (
                Some(
                    self.db
                        .as_ref()
                        .ok_or_else(|| error("vector masks require the project database"))?
                        .try_clone()?,
                ),
                self.mask_version(),
            )
        };
        Ok(TerrainMaskSnapshot {
            alive,
            instance: self.terrain_instance(),
            layer,
            document,
            requests,
            db,
            version,
        })
    }
    fn check_mask_model(&self, p: &PreparedTerrainMasks) -> Result<(), SessionError> {
        p.alive.check()?;
        self.terrain_read_guard()?;
        if p.instance != self.terrain_instance()
            || self.terrain_document(&p.layer.to_string())? != p.document
        {
            return Err(error(
                "terrain mask preparation belongs to a changed or closed document",
            ));
        }
        for old in &p.requests {
            if request(&self.project, old.layer, old.filter.clone())? != *old {
                return Err(error("a vector mask source changed during preparation"));
            }
        }
        Ok(())
    }
    /// A short, metadata-only check immediately before consuming/publishing.
    /// Caller keeps its engine lock through publication; no I/O runs here.
    pub fn terrain_masks_publication(
        &self,
        p: &PreparedTerrainMasks,
    ) -> Result<TerrainMaskPublication, SessionError> {
        self.check_mask_model(p)?;
        Ok(
            if p.requests.is_empty() || p.version == self.mask_version() {
                TerrainMaskPublication::Ready
            } else {
                TerrainMaskPublication::RevalidateDependencies
            },
        )
    }
    pub fn snapshot_terrain_mask_revalidation(
        &self,
        p: PreparedTerrainMasks,
    ) -> Result<TerrainMaskRevalidation, SessionError> {
        self.check_mask_model(&p)?;
        let snapshot = self.snapshot_terrain_masks(&p.layer.to_string())?;
        Ok(TerrainMaskRevalidation {
            previous: p,
            snapshot,
        })
    }
    /// Prepare layer `id`'s current mask dependencies without changing it,
    /// as one inline terrain job (#328, `terrain.mask.verify`, label "Verify
    /// terrain masks", stage `verify`, result `{"dependencies": [...]}`):
    /// snapshot, prepare and publication proof inside this call, revalidated
    /// up to three times if the map data moved. Cancelling the job cancels
    /// `control` (`cancelled`, nothing changed); a retried idempotency key
    /// returns the existing job.
    pub fn verify_terrain_masks_job(
        &self,
        id: &str,
        control: TerrainReadControl,
        request: JobRequest,
    ) -> Result<Started<Vec<TerrainMaskDependency>>, SessionError> {
        Ok(
            match self.verify_terrain_masks_registered(id, control, request)? {
                Started::New((_, dependencies)) => Started::New(dependencies),
                Started::Existing(record) => Started::Existing(record),
            },
        )
    }
    /// [`verify_terrain_masks_job`](Self::verify_terrain_masks_job) with
    /// the new job's id.
    pub(crate) fn verify_terrain_masks_registered(
        &self,
        id: &str,
        control: TerrainReadControl,
        request: JobRequest,
    ) -> Result<Started<(JobId, Vec<TerrainMaskDependency>)>, SessionError> {
        let cancel = control.clone();
        let mut spec = JobSpec::import("terrain.mask.verify", request)
            .labelled("Verify terrain masks")
            .on_cancel(move || cancel.cancel())
            .run_inline();
        spec.kind = JobKind::Terrain;
        let job =
            match self.register_job_with_read_cancellation(spec, control.cancellation_token())? {
                JobTicket::New(job) => job,
                JobTicket::Existing(record) => return Ok(Started::Existing(record)),
            };
        if let Err(e) = job.start_unless_cancelled(&|| control.check_cancelled().is_err()) {
            return Err(cancelled_or(&control, e));
        }
        let job_id = job.id().clone();
        job.progress("verify", 0, None);
        let result = self
            .verify_terrain_masks_now(id, &control)
            .map_err(|e| cancelled_or(&control, e));
        let value = result
            .as_ref()
            .ok()
            .map(|d| serde_json::json!({ "dependencies": d }));
        job.finish(result, Vec::new(), value)
            .map(|d| Started::New((job_id, d)))
    }
    fn verify_terrain_masks_now(
        &self,
        id: &str,
        control: &TerrainReadControl,
    ) -> Result<Vec<TerrainMaskDependency>, SessionError> {
        verify_terrain_masks_with(&self, id, control)
    }
}

/// How many times [`verify_terrain_masks_with`] revalidates before it
/// reports that the map data kept changing.
pub const MASK_VERIFY_ATTEMPTS: usize = 3;

/// Short access to a session: the FFI takes its engine lock for each call,
/// a caller already holding the session calls through directly.
pub trait SessionAccess {
    fn with_session<R>(
        &self,
        f: impl FnOnce(&Session) -> Result<R, SessionError>,
    ) -> Result<R, SessionError>;
}

impl SessionAccess for &Session {
    fn with_session<R>(
        &self,
        f: impl FnOnce(&Session) -> Result<R, SessionError>,
    ) -> Result<R, SessionError> {
        f(self)
    }
}

/// Mask verification (#328), the one loop the FFI and `terrain.mask.verify`
/// share: snapshot under `access`, prepare off it, prove publication under
/// it, and revalidate up to [`MASK_VERIFY_ATTEMPTS`] times when the map
/// data moved meanwhile. Through `invoke` the session is held throughout,
/// so nothing can move and the first proof is ready.
pub fn verify_terrain_masks_with(
    access: &impl SessionAccess,
    id: &str,
    control: &TerrainReadControl,
) -> Result<Vec<TerrainMaskDependency>, SessionError> {
    let snapshot = access.with_session(|s| s.snapshot_terrain_masks(id))?;
    let mut prepared = snapshot.prepare(control)?;
    for _ in 0..MASK_VERIFY_ATTEMPTS {
        control.check_cancelled().map_err(error)?;
        let ready = access.with_session(|s| {
            Ok(
                (s.terrain_masks_publication(&prepared)? == TerrainMaskPublication::Ready)
                    .then(|| prepared.dependencies()),
            )
        })?;
        if let Some(dependencies) = ready {
            return Ok(dependencies);
        }
        let recheck = access.with_session(|s| s.snapshot_terrain_mask_revalidation(prepared))?;
        prepared = recheck.verify(control)?;
    }
    Err(error(
        "map data kept changing during mask verification; try again",
    ))
}

/// A cancellation of `control` reported as one, whatever error the lower
/// layer turned it into.
fn cancelled_or(control: &TerrainReadControl, e: SessionError) -> SessionError {
    if control.check_cancelled().is_err() {
        SessionError::Cancelled
    } else {
        e
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terrain::*;
    use carto_core::{Crs, Layer, VectorStyle};
    use gdal::{DriverManager, raster::Buffer, spatial_ref::SpatialRef};
    fn control() -> TerrainReadControl {
        TerrainReadControl::new(128 * 1024 * 1024).unwrap()
    }
    fn setup() -> (tempfile::TempDir, Session, String, String) {
        let dir = tempfile::tempdir().unwrap();
        let dem = dir.path().join("dem.tif");
        let mut ds = DriverManager::get_driver_by_name("GTiff")
            .unwrap()
            .create_with_band_type::<f32, _>(&dem, 16, 16, 1)
            .unwrap();
        ds.set_spatial_ref(&SpatialRef::from_epsg(3857).unwrap())
            .unwrap();
        ds.set_geo_transform(&[0., 1., 0., 16., 0., -1.]).unwrap();
        ds.rasterband(1)
            .unwrap()
            .write((0, 0), (16, 16), &mut Buffer::new((16, 16), vec![1.; 256]))
            .unwrap();
        ds.close().unwrap();
        let mut session = Session::new("mask history");
        let mut source = TerrainSourceRequest::linked(dem.to_str().unwrap());
        source.vertical_unit = Some(VerticalUnit::Metres);
        let spec = TerrainImportSpec {
            sources: vec![source],
            ownership: crate::TerrainSourceOwnership::ManagedCopy,
            processing: TerrainGridRequest::SourceExtent {
                crs: Crs::Epsg { code: 3857 },
                resolution_m: 1.,
            },
            preprocessing: initial_preprocessing(),
            map_scale_denominator: 25000.,
            pipeline: None,
            parent: None,
            index: None,
        };
        let prepared = session
            .snapshot_terrain_import(spec, control())
            .unwrap()
            .prepare()
            .unwrap();
        let terrain = session
            .commit_terrain_import(prepared, "relief")
            .unwrap()
            .id;
        let db = Database::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE lakes(keep BOOLEAN,geom GEOMETRY('EPSG:3857')); INSERT INTO lakes VALUES(true,ST_GeomFromText('POLYGON((1 1,8 1,8 8,1 8,1 1))')); CREATE TABLE other(value INTEGER,geom GEOMETRY('EPSG:3857')); INSERT INTO other VALUES(1,ST_Point(0,0));").unwrap();
        session.data.set(db.try_clone().unwrap());
        session.db = Some(db);
        let lakes = Layer::new(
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
        let lid = lakes.id;
        session.project.layers.push(lakes);
        let mut pipeline = session.terrain_document(&terrain).unwrap().pipeline;
        let shade = pipeline.nodes[0].id;
        let color = pipeline.nodes[1].id;
        let mask = TerrainNodeId::new();
        let flatten = TerrainNodeId::new();
        pipeline.nodes.push(TerrainNode {
            id: mask,
            enabled: true,
            bypass: None,
            operation: TerrainOperation::VectorMaskV1 {
                layer: lid,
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
            .find(|n| n.id == color)
            .unwrap()
            .operation = TerrainOperation::ShadeToColorV1 {
            shade: TerrainInput::Node { id: flatten },
        };
        session.set_terrain_pipeline(&terrain, pipeline).unwrap();
        (dir, session, terrain, lid.to_string())
    }
    #[test]
    fn unrelated_data_changes_revalidate_without_discarding_prepared_masks() {
        let (_dir, mut s, terrain, _) = setup();
        let c = control();
        let p = s
            .snapshot_terrain_masks(&terrain)
            .unwrap()
            .prepare(&c)
            .unwrap();
        let before = p.dependencies()[0].sha256.clone();
        s.db.as_ref()
            .unwrap()
            .execute_batch("UPDATE other SET value=2")
            .unwrap();
        s.invalidate_data();
        assert_eq!(
            s.terrain_masks_publication(&p).unwrap(),
            TerrainMaskPublication::RevalidateDependencies
        );
        let p = s
            .snapshot_terrain_mask_revalidation(p)
            .unwrap()
            .verify(&c)
            .unwrap();
        assert_eq!(
            s.terrain_masks_publication(&p).unwrap(),
            TerrainMaskPublication::Ready
        );
        assert_eq!(p.dependencies()[0].sha256, before);
    }
    #[test]
    fn selected_attribute_edit_undo_visibility_missing_and_reopen_keep_dependencies_editable() {
        let (dir, mut s, terrain, lakes) = setup();
        let c = control();
        let p = s
            .snapshot_terrain_masks(&terrain)
            .unwrap()
            .prepare(&c)
            .unwrap();
        let initial = p.dependencies()[0].sha256.clone();
        s.set_column(&lakes, "keep", "false").unwrap();
        assert!(
            s.snapshot_terrain_mask_revalidation(p)
                .unwrap()
                .verify(&c)
                .is_err()
        );
        let changed = s
            .snapshot_terrain_masks(&terrain)
            .unwrap()
            .prepare(&c)
            .unwrap();
        assert_ne!(changed.dependencies()[0].sha256, initial);
        s.undo().unwrap();
        let restored = s
            .snapshot_terrain_masks(&terrain)
            .unwrap()
            .prepare(&c)
            .unwrap();
        assert_eq!(restored.dependencies()[0].sha256, initial);
        let id = s.existing_layer(&lakes).unwrap();
        s.project.layer_mut(id).unwrap().visible = false;
        assert_eq!(
            s.terrain_masks_publication(&restored).unwrap(),
            TerrainMaskPublication::Ready
        );
        s.remove_layer(&lakes).unwrap();
        assert!(
            s.terrain_mask_metadata(&terrain)
                .unwrap()
                .iter()
                .any(|m| m.diagnostic.is_some())
        );
        assert!(s.snapshot_terrain_masks(&terrain).is_err());
        let saved = dir.path().join("broken.bcarto");
        s.save_package(&saved).unwrap();
        let reopened = Session::open_package(&saved).unwrap();
        assert!(
            reopened
                .terrain_mask_metadata(&terrain)
                .unwrap()
                .iter()
                .any(|m| m.diagnostic.is_some())
        );
        assert_eq!(
            s.terrain_document(&terrain).unwrap(),
            reopened.terrain_document(&terrain).unwrap()
        );
        s.undo().unwrap();
        assert_eq!(
            s.snapshot_terrain_masks(&terrain)
                .unwrap()
                .prepare(&c)
                .unwrap()
                .dependencies()[0]
                .sha256,
            initial
        );
    }
    #[test]
    fn stale_model_other_document_and_cancellation_do_not_publish_or_mutate() {
        let (_dir, mut s, terrain, lakes) = setup();
        let c = control();
        let p = s
            .snapshot_terrain_masks(&terrain)
            .unwrap()
            .prepare(&c)
            .unwrap();
        let other = Session::new("different");
        assert!(other.terrain_masks_publication(&p).is_err());
        let before = s.project_json().unwrap();
        let canceled = control();
        canceled.cancel();
        assert!(
            s.snapshot_terrain_masks(&terrain)
                .unwrap()
                .prepare(&canceled)
                .is_err()
        );
        assert_eq!(s.project_json().unwrap(), before);
        s.remove_layer(&lakes).unwrap();
        assert!(s.terrain_masks_publication(&p).is_err());
    }
    #[test]
    fn closed_document_refuses_capture_preparation_and_publication_but_read_only_can_inspect() {
        let (_dir, mut s, terrain, _) = setup();
        s.set_terrain_edit_permission(false);
        let c = control();
        let snapshot = s.snapshot_terrain_masks(&terrain).unwrap();
        let prepared = s
            .snapshot_terrain_masks(&terrain)
            .unwrap()
            .prepare(&c)
            .unwrap();
        assert_eq!(
            s.terrain_masks_publication(&prepared).unwrap(),
            TerrainMaskPublication::Ready
        );
        let before = s.project_json().unwrap();
        s.close_terrain_authoring();
        assert!(matches!(
            s.terrain_masks_publication(&prepared),
            Err(SessionError::Cancelled)
        ));
        assert!(matches!(
            s.snapshot_terrain_masks(&terrain),
            Err(SessionError::Cancelled)
        ));
        assert!(matches!(snapshot.prepare(&c), Err(SessionError::Cancelled)));
        assert_eq!(s.project_json().unwrap(), before);
    }
    #[test]
    fn mask_preset_remaps_every_typed_edge_and_preserves_explicit_vector_identity() {
        let (_dir, mut s, terrain, lakes) = setup();
        let mut pipeline = s.terrain_document(&terrain).unwrap().pipeline;
        let mask = pipeline.nodes[2].id;
        let invert = TerrainNodeId::new();
        let combine = TerrainNodeId::new();
        let feather = TerrainNodeId::new();
        pipeline.nodes.extend([
            TerrainNode {
                id: invert,
                enabled: true,
                bypass: None,
                operation: TerrainOperation::InvertMaskV1 {
                    mask: TerrainInput::Node { id: mask },
                },
            },
            TerrainNode {
                id: combine,
                enabled: true,
                bypass: None,
                operation: TerrainOperation::CombineMaskV1 {
                    left: TerrainInput::Node { id: mask },
                    right: TerrainInput::Node { id: invert },
                    mode: TerrainMaskCombine::Union,
                },
            },
            TerrainNode {
                id: feather,
                enabled: true,
                bypass: None,
                operation: TerrainOperation::FeatherMaskV1 {
                    mask: TerrainInput::Node { id: combine },
                    sigma_m: 1.,
                },
            },
        ]);
        if let TerrainOperation::FlattenShadeV1 { mask, .. } = &mut pipeline.nodes[3].operation {
            *mask = TerrainInput::Node { id: feather };
        }
        s.set_terrain_pipeline(&terrain, pipeline).unwrap();
        let original = s.terrain_document(&terrain).unwrap();
        s.save_terrain_preset(&terrain, "lake relief").unwrap();
        s.set_terrain_pipeline(&terrain, initial_pipeline())
            .unwrap();
        let before = s.terrain_document(&terrain).unwrap();
        s.apply_named_terrain_preset(&terrain, "lake relief")
            .unwrap();
        let applied = s.terrain_document(&terrain).unwrap();
        applied.validate_storage().unwrap();
        assert_ne!(original.pipeline.nodes[2].id, applied.pipeline.nodes[2].id);
        let masks = s.terrain_mask_metadata(&terrain).unwrap();
        assert_eq!(
            masks[0].vector_layer,
            Some(s.existing_layer(&lakes).unwrap())
        );
        assert_eq!(masks[0].filter.as_deref(), Some("keep"));
        let prepared = s
            .snapshot_terrain_masks(&terrain)
            .unwrap()
            .prepare(&control())
            .unwrap();
        assert_eq!(prepared.dependencies().len(), 1);
        s.undo().unwrap();
        assert_eq!(s.terrain_document(&terrain).unwrap(), before);
        s.redo().unwrap();
        assert_eq!(s.terrain_document(&terrain).unwrap(), applied);
    }
}
