//! Same frame-local diagnostics for Layout, proof and print delivery.
//! Acknowledgements cover the exact observed mask, geometry and camera.
//! No warning receipt ever qualifies the draft renderer for publication.
use super::{
    FindingCode, FindingSeverity, FindingTarget, Page, PreflightReport, Session, SessionError,
};
use crate::{page_terrain::raster_size, scene_compare::Visibility, scene_surface::SceneSurface};
use carto_core::{
    ArtId, ArtKind, ArtNode, LayerId, SceneId, art::terrain_frame::resolve, scene::Scene,
    scene_view::ScenePose,
};
use carto_terrain::TerrainReadControl;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use uuid::Uuid;

mod dependencies;
pub(super) use dependencies::Dependencies;
mod checks;
#[cfg(test)]
mod tests;

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum Action {
    RepairSource,
    CompareCameras,
    ReviewLabels,
    InspectRoutes,
    ReviewResolution,
    ReviewRights,
    ReviewEffects,
}

/// Keep IDs distinct even where a scene layer supplies multiple landmarks.
/// Existing print navigation uses the enclosing Artwork target.
#[derive(Serialize)]
#[serde(tag = "reason", rename_all = "snake_case")]
enum Issue {
    Source {
        layer_id: Option<LayerId>,
        missing_samples: Option<u32>,
    },
    Visibility {
        layer_id: LayerId,
        feature_id: Uuid,
        label_id: Option<Uuid>,
        status: Visibility,
    },
    Label {
        label_id: String,
        feature_id: String,
        status: Visibility,
        related_label_ids: Vec<String>,
    },
    Route {
        layer_id: LayerId,
        feature_id: Uuid,
    },
    Resolution {
        effective_ppi: [f64; 2],
        source_ppi: f64,
        required_ppi: f64,
        requested_pixels: [u64; 2],
    },
    Rights {
        layer_id: LayerId,
        credits: Vec<String>,
    },
    Effect {
        layer_id: Option<LayerId>,
    },
}

impl Issue {
    fn identity(&self) -> (FindingCode, Action) {
        use Action::*;
        use FindingCode::*;
        match self {
            Self::Source { .. } => (TerrainSource, RepairSource),
            Self::Visibility { .. } => (TerrainVisibility, CompareCameras),
            Self::Label { .. } => (TerrainLabel, ReviewLabels),
            Self::Route { .. } => (TerrainRoute, InspectRoutes),
            Self::Resolution { .. } => (TerrainPpi, ReviewResolution),
            Self::Rights { .. } => (TerrainRights, ReviewRights),
            Self::Effect { .. } => (TerrainEffect, ReviewEffects),
        }
    }
}

#[derive(Serialize)]
struct Evidence<'a> {
    approval_fingerprint: &'a str,
    scene_id: SceneId,
    message: String,
    action: Action,
    #[serde(flatten)]
    issue: Issue,
}

struct Review<'a> {
    report: &'a mut PreflightReport,
    target: FindingTarget,
    scene_id: SceneId,
    fingerprint: String,
}

impl Review<'_> {
    fn emit(
        &mut self,
        severity: FindingSeverity,
        issue: Issue,
        message: impl Into<String>,
    ) -> Result<(), SessionError> {
        let (code, action) = issue.identity();
        let evidence = Evidence {
            approval_fingerprint: &self.fingerprint,
            scene_id: self.scene_id,
            action,
            message: message.into(),
            issue,
        };
        self.report.push(
            code,
            severity,
            self.target,
            serde_json::to_value(evidence)?,
            None,
        );
        Ok(())
    }
}

struct Frame<'a> {
    scene: &'a Scene,
    node: &'a ArtNode,
    pose: ScenePose,
    grid: &'a SceneSurface,
    size: [f64; 2],
    film: [u32; 2],
    control: &'a TerrainReadControl,
}

fn grid_digest(grid: &SceneSurface) -> Result<[u8; 32], SessionError> {
    let mut hash = Sha256::new();
    hash.update(serde_json::to_vec(&(
        &grid.generation,
        grid.width,
        grid.height,
        grid.stride,
        &grid.features,
    ))?);
    for h in &grid.heights_m {
        hash.update(h.unwrap_or(f32::NAN).to_le_bytes());
    }
    hash.update(&grid.rgba);
    if let Some(texture) = &grid.textures {
        hash.update(serde_json::to_vec(&texture.water_fingerprint)?);
        hash.update(&texture.water_mask);
    }
    Ok(hash.finalize().into())
}

pub(super) fn inspect(
    s: &Session,
    page: &Page,
    dependencies: Option<&Dependencies>,
    report: &mut PreflightReport,
) -> Result<(), SessionError> {
    // One verified, bounded read per distinct scene on this page, released
    // before advancing to the next. Never query scenes on excluded pages.
    let mut scenes: BTreeMap<SceneId, Vec<ArtId>> = BTreeMap::new();
    crate::page_terrain::visible(&page.items, &mut |node| {
        if let ArtKind::TerrainFrame { scene_id, .. } = node.kind {
            scenes.entry(scene_id).or_default().push(node.id);
        }
    });
    for (scene_id, frames) in scenes {
        // Native heights and appearance are checked on the same lattice
        // as proof. The grant is per distinct scene, never per page.
        let control = match dependencies {
            Some(d) => d.read_control(crate::terrain_proof::PROOF_MEMORY_BYTES)?,
            None => TerrainReadControl::new(crate::terrain_proof::PROOF_MEMORY_BYTES)?,
        };
        dependencies::with_surface(s, scene_id, dependencies, &control, |surface| {
            let digest = surface.map(grid_digest).transpose()?;
            let scene = s.project.scene(scene_id);
            for art_id in frames {
                control.check_cancelled()?;
                let node = page
                    .art(art_id)
                    .ok_or_else(|| SessionError::Other("The terrain frame changed.".into()))?;
                let ArtKind::TerrainFrame {
                    w,
                    h,
                    required_features,
                    ..
                } = &node.kind
                else {
                    continue;
                };
                let fingerprint = format!(
                    "{:x}",
                    Sha256::digest(serde_json::to_vec(&(
                        "terrain-page-review-v1",
                        report.document_id,
                        report.revision,
                        page.id,
                        node,
                        s.project.world_transform(art_id),
                        scene,
                        digest,
                    ))?)
                );
                let mut review = Review {
                    report,
                    target: FindingTarget::Artwork {
                        page_id: page.id,
                        art_id,
                    },
                    scene_id,
                    fingerprint,
                };
                let pose = resolve(&s.project, &node.kind).ok();
                let (Some(grid), Some(scene), Some(pose)) = (surface, scene, pose) else {
                    let message = if pose.is_none() {
                        "Relink this terrain frame to its scene and saved view."
                    } else {
                        "Terrain, a mask or a selected feature could not be verified. Restore the local sources and run preflight again."
                    };
                    review.emit(
                        FindingSeverity::Error,
                        Issue::Source {
                            layer_id: scene.map(|s| s.surface.layer),
                            missing_samples: None,
                        },
                        message,
                    )?;
                    for item in required_features {
                        review.emit(
                        FindingSeverity::Error,
                        Issue::Visibility {
                            layer_id: item.layer_id,
                            feature_id: item.feature_id,
                            label_id: None,
                            status: Visibility::Unknown,
                        },
                        format!(
                            "Required feature “{}” cannot be checked until its scene is available.",
                            item.key
                        ),
                    )?;
                    }
                    continue;
                };
                let frame = Frame {
                    scene,
                    node,
                    pose,
                    grid,
                    size: [*w, *h],
                    film: raster_size(*w, *h),
                    control: &control,
                };
                frame.inspect(s, &mut review)?;
            }
            Ok(())
        })?;
    }
    Ok(())
}
