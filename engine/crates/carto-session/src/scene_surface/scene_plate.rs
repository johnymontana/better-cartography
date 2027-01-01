//! Immutable native terrain colour plates. Scene reads, the global text
//! solve and projection happen before any individual page crop is requested.
use super::{PreparedSceneSurface, SceneSurface, SceneSurfaceSnapshot, SurfaceTask};
use crate::{
    JobRequest, Session, SessionError,
    page_terrain::{Frame, frame_overlays, visible},
    scene_labels::capture_label_context,
    terrain_assets::PreparedTerrainSources,
};
use carto_core::{
    ArtId, ArtKind, PageId, Project, SceneId,
    art::{
        image::page_size,
        terrain_frame::resolve,
        transform::{Affine, invert},
    },
    display_list::{ImageItem, ImagePixels},
    feature_override::SourcePath,
    terrain::TerrainQuality,
};
use carto_render::page::{TerrainArtwork, TerrainImages};
use carto_terrain::TerrainReadControl;
use serde::Serialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

mod spool;
mod window;
use spool::Plate;
#[cfg(test)]
mod tests;

fn invalid(message: impl Into<String>) -> SessionError {
    SessionError::Other(message.into())
}

fn stale() -> SessionError {
    invalid("The page, camera or terrain source changed. Prepare the plate again.")
}

#[derive(Clone, Copy, Debug, Default, Serialize)]
pub(crate) struct PlateUsage {
    pub frames: u32,
    pub tiles: u32,
    pub tile_side: u32,
    pub disk_bytes: u64,
    pub peak_memory_bytes: u64,
}

struct Placement {
    frame: Frame,
    has_labels: bool,
    label_memory: Option<carto_terrain::TerrainMemoryReservation>,
    inverse: Affine,
    result: Option<(Plate, TerrainArtwork)>,
}

struct Evidence {
    owner: crate::AgentDocumentControl,
    data: Option<crate::DataVersion>,
    sources: Vec<PreparedTerrainSources>,
}

pub(crate) struct PagePlates {
    pub(crate) size_pt: [f64; 2],
    page: PageId,
    revision: u64,
    ppi: f64,
    placements: BTreeMap<ArtId, Placement>,
    prepared: Vec<PreparedSceneSurface>,
    evidence: Option<Evidence>,
    usage: PlateUsage,
    warnings: Vec<String>,
}

impl Session {
    pub(crate) fn snapshot_plate_surface(
        &self,
        scene_id: SceneId,
        control: TerrainReadControl,
    ) -> Result<SceneSurfaceSnapshot, SessionError> {
        self.capture_scene_surface(
            &scene_id.to_string(),
            None,
            self.revision(),
            control,
            JobRequest::default(),
            SurfaceTask::Plate,
        )?
        .into_new()
    }
}

impl PagePlates {
    pub(crate) fn new(
        project: &Project,
        page: PageId,
        ppi: f64,
        tile_side: u32,
        max_disk_bytes: u64,
    ) -> Result<Self, SessionError> {
        if !(64..=1024).contains(&tile_side) || !(72.0..=450.0).contains(&ppi) {
            return Err(invalid(
                "Use 72 to 450 ppi and 64 to 1,024 pixel terrain tiles.",
            ));
        }
        let source = project.page(page).ok_or_else(stale)?;
        let mut frames = Vec::new();
        visible(&source.items, &mut |node| frames.push(node.id));
        let mut placements = BTreeMap::new();
        let mut usage = PlateUsage {
            tile_side,
            ..Default::default()
        };
        for id in frames {
            let node = source.art(id).ok_or_else(stale)?;
            let ArtKind::TerrainFrame {
                scene_id,
                w,
                h,
                labels,
                ..
            } = &node.kind
            else {
                return Err(stale());
            };
            let world = project.world_transform(id).ok_or_else(stale)?;
            let inverse = invert(&world).ok_or_else(stale)?;
            if project
                .art_chain(id)
                .ok_or_else(stale)?
                .iter()
                .any(|n| n.appearance.effects().iter().any(|e| e.enabled()))
            {
                return Err(invalid(format!(
                    "Remove effects from terrain frame “{}” and enclosing groups before preparing the plate.",
                    node.name
                )));
            }
            let size = page_size(&world, *w, *h).map(|n| (n * ppi / 72.).round() as u32);
            if !size.iter().all(|n| (1..=32768).contains(n)) {
                return Err(invalid(format!(
                    "Resize terrain frame “{}” so each side is 1 to 32,768 pixels at the requested resolution.",
                    node.name
                )));
            }
            let bytes = u64::from(size[0]) * u64::from(size[1]) * 4;
            usage.disk_bytes = usage.disk_bytes.checked_add(bytes)
                .filter(|b|*b<=max_disk_bytes)
                .ok_or_else(|| invalid(format!(
                    "Adding terrain frame “{}” would exceed the private disk budget. Reduce the frame size and retry.",
                    node.name
                )))?;
            usage.frames += 1;
            let frame = Frame {
                scene: *scene_id,
                pose: resolve(project, &node.kind).map_err(invalid)?,
                size,
                size_pt: [*w, *h],
                lettering: None,
            };
            placements.insert(
                id,
                Placement {
                    frame,
                    has_labels: !labels.is_empty(),
                    label_memory: None,
                    inverse,
                    result: None,
                },
            );
        }
        Ok(Self {
            page,
            size_pt: source.size_pt,
            revision: project.revision,
            ppi,
            placements,
            prepared: Vec::new(),
            evidence: None,
            usage,
            warnings: Vec::new(),
        })
    }

    pub(crate) fn scenes(&self) -> BTreeSet<SceneId> {
        self.placements.values().map(|p| p.frame.scene).collect()
    }

    /// Run shaped artwork bounds and obstacle capture on the worker,
    /// against the immutable project used for the page display list.
    pub(crate) fn prepare_labels(
        &mut self,
        project: &Project,
        control: &TerrainReadControl,
    ) -> Result<(), SessionError> {
        if project.revision != self.revision || project.page(self.page).is_none() {
            return Err(stale());
        }
        for (&id, p) in &mut self.placements {
            control.check_cancelled()?;
            if p.has_labels {
                p.label_memory = Some(control.reserve_bytes(2 << 20)?);
                p.frame.lettering = Some(Arc::new(capture_label_context(project, id)?));
            }
        }
        Ok(())
    }

    pub(crate) fn add(&mut self, mut prepared: PreparedSceneSurface) -> Result<(), SessionError> {
        if let Err(error) = self.build(&mut prepared) {
            let error = match error {
                SessionError::Terrain(carto_terrain::TerrainReadError::Cancelled) => {
                    SessionError::Cancelled
                }
                other => other,
            };
            return prepared.job.finish(Err(error), Vec::new(), None);
        }
        self.prepared.push(prepared);
        Ok(())
    }

    fn build(&mut self, prepared: &mut PreparedSceneSurface) -> Result<(), SessionError> {
        let proof = &prepared.proof;
        let control = &proof.control;
        proof.lease.check()?;
        let scene = &proof.scene;
        let grid = &mut prepared.result;
        if self.evidence.is_some()
            || proof.revision != self.revision
            || grid.stride != 1
            || !self
                .placements
                .values()
                .any(|p| p.frame.scene == scene.id && p.result.is_none())
        {
            return Err(stale());
        }
        if scene
            .features
            .iter()
            .filter(|f| f.visible && !f.suppressed)
            .any(|f| !grid.features.iter().any(|o| o.feature_id == f.id))
        {
            return Err(invalid(
                "A selected terrain feature is unavailable. Repair its source before proofing.",
            ));
        }
        let (routes, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut grid.features)
            .into_iter()
            .partition(|f| {
                matches!(
                    &f.path,
                    SourcePath::LineString(_) | SourcePath::MultiLineString(_)
                )
            });
        if routes.iter().any(|r| !crate::scene_routes::supported(r)) {
            return Err(invalid(
                "Only visible ground routes can be included on a terrain plate.",
            ));
        }
        grid.features = rest;
        let progress = |current, total| prepared.job.progress("plate", current, Some(total));
        for p in self
            .placements
            .values_mut()
            .filter(|p| p.frame.scene == scene.id)
        {
            let frame = &p.frame;
            proof.lease.check()?;
            if p.has_labels && frame.lettering.is_none() {
                return Err(stale());
            }
            // Cover transient routes (up to 65,536 commands), shaped
            // lettering and obstacles before committing any IR allocation.
            let workspace = control.reserve_bytes(
                (if routes.is_empty() { 0 } else { 16 << 20 })
                    + (if frame.lettering.is_some() {
                        2 << 20
                    } else {
                        0
                    })
                    + 256,
            )?;
            let solved = frame_overlays(grid, &routes, frame, control)?;
            self.warnings.extend(solved.warnings);
            let hold = control.reserve_bytes(solved.bytes + 256)?;
            drop(workspace);
            let image = ImageItem {
                width: 1,
                height: 1,
                dest: [0., 0., frame.size_pt[0] as f32, frame.size_pt[1] as f32],
                rgba: ImagePixels::with_terrain_owner(
                    vec![0; 4],
                    Arc::new(hold),
                    TerrainQuality::Preview,
                ),
            };
            let artwork = TerrainArtwork {
                image,
                overlays: solved.items.into(),
            };
            let plate = Plate::build(
                grid,
                frame,
                self.ppi,
                self.usage.tile_side,
                control,
                &progress,
            )?;
            self.usage.tiles = self
                .usage
                .tiles
                .checked_add(plate.tiles)
                .ok_or_else(stale)?;
            self.usage.peak_memory_bytes = self.usage.peak_memory_bytes.max(control.peak_bytes());
            p.result = Some((plate, artwork));
            p.frame.lettering = None;
            p.label_memory = None;
        }
        proof.lease.check()
    }

    pub(crate) fn images(&self) -> Result<TerrainImages, SessionError> {
        self.placements
            .iter()
            .map(|(&id, p)| {
                let (_, art) = p.result.as_ref().ok_or_else(stale)?;
                Ok((id, art.clone()))
            })
            .collect()
    }

    /// Finish the captured scene jobs only in their original live document.
    /// The spooled plate no longer needs to retain the elevation grid.
    pub(crate) fn finish(&mut self, s: &Session) -> Result<(), SessionError> {
        if self.evidence.is_some() || self.placements.values().any(|p| p.result.is_none()) {
            return Err(stale());
        }
        let mut sources = Vec::new();
        for prepared in self.prepared.drain(..) {
            sources.push(prepared.sources.clone());
            s.finish_scene_surface(prepared)?;
        }
        self.evidence = Some(Evidence {
            owner: s.agent_document_control(),
            data: s.mask_version(),
            sources,
        });
        self.verify(s)
    }

    pub(crate) fn verify(&self, s: &Session) -> Result<(), SessionError> {
        let evidence = self.evidence.as_ref().ok_or_else(stale)?;
        s.check_revision(Some(self.revision))?;
        if evidence.owner.is_closed()
            || !evidence.owner.same_document(&s.agent_document_control())
            || evidence.data != s.mask_version()
            || s.project.page(self.page).is_none()
        {
            return Err(stale());
        }
        let control = TerrainReadControl::new(64 * 1024)?;
        for source in &evidence.sources {
            source.sources.check_source_revisions(&control)?;
        }
        Ok(())
    }

    pub(crate) fn usage(&self) -> PlateUsage {
        self.usage
    }
    pub(crate) fn warnings(&self) -> &[String] {
        &self.warnings
    }
}

/// Vector writers replace the exact placeholder in the authored display
/// list, retaining its transform, clip and paint order. Read one strip of
/// native frame pixels at a time without exposing a spool path or tile ID.
pub(crate) struct PlateImages<'a> {
    pub films: BTreeMap<u64, [u32; 2]>,
    slots: BTreeMap<u64, &'a Plate>,
}

impl PagePlates {
    pub(crate) fn plate_images(&self) -> Result<PlateImages<'_>, SessionError> {
        let mut slots = BTreeMap::new();
        for placement in self.placements.values() {
            let (plate, art) = placement.result.as_ref().ok_or_else(stale)?;
            if slots
                .insert(art.image.rgba.cache_identity(), plate)
                .is_some()
            {
                return Err(stale());
            }
        }
        let films = slots.iter().map(|(&id, plate)| (id, plate.film)).collect();
        Ok(PlateImages { films, slots })
    }
}

impl PlateImages<'_> {
    pub(crate) fn rows(
        &self,
        id: u64,
        first: u32,
        count: u32,
        control: &TerrainReadControl,
    ) -> Result<ImagePixels, SessionError> {
        let plate = self.slots.get(&id).ok_or_else(stale)?;
        plate.read([0, first, plate.film[0], count], plate.film, control)
    }
}
