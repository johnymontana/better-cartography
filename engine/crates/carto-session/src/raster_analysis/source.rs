//! Resolve one analytical input. The resolver retains managed-file leases
//! and never interprets a map style, terrain render node, or remote tile URL.
use super::*;
use carto_core::terrain::{SourceRevision, TerrainLocation};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RasterInput {
    pub layer: LayerId,
    pub terrain_source: Option<TerrainSourceId>,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct RasterChoice {
    pub input: RasterInput,
    pub name: String,
}
pub struct RasterSourceSnapshot {
    guard: crate::terrain::TerrainReadGuard,
    agent: Option<crate::AgentRunControl>,
    pub revision: u64,
    pub(super) location: PathBuf,
    expected: Option<String>,
    pub(super) hold: Option<crate::terrain_assets::ManagedAssetLease>,
    pub(super) terrain: Option<TerrainRasterIdentity>,
}
impl RasterSourceSnapshot {
    pub(crate) fn status_digest(
        &self,
        control: &TerrainReadControl,
    ) -> Result<String, SessionError> {
        let lease = self.guard.register(control)?;
        let _agent_read = self
            .agent
            .as_ref()
            .map(|run| run.track_read_cancellation(control.cancellation_token()))
            .transpose()?;
        let digest = carto_data::raster_prepare::source_digest(&self.location, control)?;
        lease.check()?;
        result::signature(&(&digest, &self.terrain))
    }
    pub fn inspect(
        &self,
        spec: RasterPreparation,
        control: &TerrainReadControl,
    ) -> Result<RasterPreparationPlan, SessionError> {
        let lease = self.guard.register(control)?;
        let _agent_read = self
            .agent
            .as_ref()
            .map(|run| run.track_read_cancellation(control.cancellation_token()))
            .transpose()?;
        let plan = RasterPreparationPlan::inspect(&self.location, spec, control)?;
        if self
            .expected
            .as_ref()
            .is_some_and(|hash| hash != &plan.info.source_sha256)
        {
            return Err(err(
                "The source bytes differ from the layer’s recorded revision. Refresh or restore the source first.",
            ));
        }
        lease.check()?;
        Ok(plan)
    }
    pub fn header(
        &self,
        control: &TerrainReadControl,
    ) -> Result<carto_data::raster_prepare::RasterSourceInfo, SessionError> {
        let lease = self.guard.register(control)?;
        let _agent_read = self
            .agent
            .as_ref()
            .map(|run| run.track_read_cancellation(control.cancellation_token()))
            .transpose()?;
        let header = carto_data::raster_prepare::inspect_source(&self.location, control)?;
        lease.check()?;
        Ok(header)
    }
}
impl Session {
    pub fn raster_preparation_inputs(&self) -> Vec<RasterChoice> {
        fn visit(layers: &[Layer], list: &mut Vec<RasterChoice>) {
            for layer in layers {
                match &layer.kind {
                    LayerKind::Raster {
                        source: RasterSource::File { path, .. },
                        ..
                    } if !path.to_string_lossy().contains("://") => {
                        list.push(RasterChoice {
                            input: RasterInput {
                                layer: layer.id,
                                terrain_source: None,
                            },
                            name: layer.name.clone(),
                        });
                    }
                    LayerKind::Terrain { document } => {
                        for (i, s) in document.sources.iter().enumerate() {
                            if matches!(
                                s.location,
                                TerrainLocation::Managed { .. }
                                    | TerrainLocation::LinkedFile { .. }
                            ) {
                                list.push(RasterChoice {
                                    input: RasterInput {
                                        layer: layer.id,
                                        terrain_source: Some(s.id),
                                    },
                                    name: format!("{} · source {}", layer.name, i + 1),
                                });
                            }
                        }
                    }
                    LayerKind::Group { children } => visit(children, list),
                    _ => {}
                }
            }
        }
        let mut list = Vec::new();
        visit(&self.project.layers, &mut list);
        list
    }
    pub fn snapshot_raster_input(
        &self,
        input: RasterInput,
    ) -> Result<RasterSourceSnapshot, SessionError> {
        let layer = self
            .project
            .layer(input.layer)
            .ok_or_else(|| err("The raster source layer was removed"))?;
        let (path, managed, terrain, expected) = match (&layer.kind, input.terrain_source) {
            (
                LayerKind::Raster {
                    source: RasterSource::File { path, managed },
                    ..
                },
                None,
            ) => (
                path.clone(),
                managed.as_ref(),
                None,
                managed.as_ref().map(|f| f.sha256.clone()),
            ),
            (LayerKind::Terrain { document }, Some(id)) => {
                let s = document
                    .sources
                    .iter()
                    .find(|s| s.id == id)
                    .ok_or_else(|| err("Select an existing source of this terrain layer"))?;
                let info = Some(TerrainRasterIdentity {
                    source_id: id,
                    elevation_band: s.band.clone(),
                    provenance: s.provenance.clone(),
                });
                let expected = match &s.revision {
                    Some(SourceRevision::Sha256 { value }) => Some(value.clone()),
                    _ => None,
                };
                match &s.location {
                    TerrainLocation::Managed { file } => (
                        PathBuf::from(&file.path),
                        Some(file),
                        info,
                        Some(file.sha256.clone()),
                    ),
                    TerrainLocation::LinkedFile { path } => {
                        (PathBuf::from(path), None, info, expected)
                    }
                    _ => {
                        return Err(err(
                            "Prepare a local self-contained GeoTIFF before analyzing this terrain source",
                        ));
                    }
                }
            }
            _ => {
                return Err(err(
                    "Select a file raster or an explicit local tile of a terrain layer",
                ));
            }
        };
        let hold = managed
            .map(|f| self.terrain_assets.require(std::slice::from_ref(f)))
            .transpose()?
            .and_then(|mut leases| leases.pop());
        let location = hold.as_ref().map_or(path, |l| l.path().to_owned());
        Ok(RasterSourceSnapshot {
            guard: self.terrain_read_guard()?,
            agent: self.active_agent_run(),
            revision: self.revision(),
            location,
            expected,
            hold,
            terrain,
        })
    }
}

impl RasterSourceSnapshot {
    pub(crate) fn read_points<T>(
        &self,
        crs: &carto_core::Crs,
        sampling: carto_core::raster_samples::PointSampling,
        staging: &std::path::Path,
        ctl: &TerrainReadControl,
        read: impl FnOnce(
            Option<&mut carto_data::raster_samples::PointRaster>,
        ) -> Result<T, SessionError>,
    ) -> Result<T, SessionError> {
        // Only a confirmed absent file produces missing_tile. Permission, driver,
        // integrity, resource and cancellation faults remain actionable errors.
        let lease = self.guard.register(ctl)?;
        let _agent_read = self
            .agent
            .as_ref()
            .map(|a| a.track_read_cancellation(ctl.cancellation_token()))
            .transpose()?;
        let mut raster = match std::fs::metadata(&self.location) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(err(e)),
            Ok(_) => {
                let vertical = self
                    .terrain
                    .as_ref()
                    .filter(|t| t.elevation_band.band == sampling.band)
                    .map(|t| t.elevation_band.vertical_reference.clone())
                    .unwrap_or(carto_core::terrain::VerticalReference::Unknown);
                let r = carto_data::raster_samples::PointRaster::open(
                    &self.location,
                    staging,
                    crs,
                    sampling,
                    vertical,
                    ctl,
                )?;
                if self
                    .expected
                    .as_ref()
                    .is_some_and(|h| h != &r.evidence.source_sha256)
                {
                    return Err(err(
                        "The source differs from its recorded revision. Refresh or restore it before sampling.",
                    ));
                }
                Some(r)
            }
        };
        let result = read(raster.as_mut());
        if let Some(r) = raster {
            r.check_source()?;
        }
        lease.check()?;
        result
    }
    pub(crate) fn sampled_source(
        &self,
        r: &carto_data::raster_samples::PointRaster,
        store: &TerrainAssetStore,
        ctl: &TerrainReadControl,
    ) -> Result<(ManagedTerrainFile, bool), SessionError> {
        if let Some(held) = &self.hold {
            return Ok((held.descriptor().clone(), false));
        }
        let file = ManagedTerrainFile {
            path: format!("assets/sources/{}.tif", r.evidence.source_sha256),
            sha256: r.evidence.source_sha256.clone(),
            bytes: r.evidence.source_bytes,
        };
        store.import_file(&r.snapshot, Some(&file), ctl)?;
        Ok((file, true))
    }
    pub(crate) fn terrain_identity(&self) -> Option<TerrainRasterIdentity> {
        self.terrain.clone()
    }
}
