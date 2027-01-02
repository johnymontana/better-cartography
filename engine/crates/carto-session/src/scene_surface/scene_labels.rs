//! Terrain lettering belongs to one page frame. The checked surface and
//! current camera supply proposals, never replacement source identities.
use super::{
    SceneSurface,
    scene_compare::{Visibility, area_anchor, check_frame_clip},
    visibility::classify,
};
use crate::{
    SessionError,
    page_terrain::labels::{LabelObstacles, obstacles, solve_labels},
    terrain_source::problem,
};
use carto_core::{
    ArtId, ArtKind, Project, SceneId,
    art::{group, terrain_frame::TerrainLabel},
    feature_override::SourcePath,
    scene::Scene,
    scene_feature::{SceneFeature, SceneHeight, SceneRole},
    scene_view::ScenePose,
};
use carto_terrain::TerrainReadControl;
use serde::Serialize;
use std::collections::BTreeSet;
use uuid::Uuid;

mod edit;
mod read;
pub use edit::TerrainLabelEdit;
pub use read::{PreparedSceneLabels, SceneLabelsSnapshot, TerrainLabelRead};
#[cfg(test)]
pub(crate) mod tests;

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct TerrainLabelReport {
    pub art_id: String,
    pub revision: u64,
    pub width_pt: f64,
    pub height_pt: f64,
    pub labels: Vec<TerrainLabelReview>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct TerrainLabelReview {
    /// None means an automatic suggestion with no document item yet.
    pub id: Option<String>,
    pub feature_id: String,
    pub key: String,
    pub text: String,
    pub priority: i32,
    pub pinned: bool,
    pub suppressed: bool,
    pub leader: bool,
    pub approved: bool,
    pub visibility: Visibility,
    pub anchor_m: [f64; 2],
    pub anchor_pt: Option<[f64; 2]>,
    pub approved_anchor_pt: Option<[f64; 2]>,
    pub baseline_pt: Option<[f64; 2]>,
    pub bounds_pt: Option<[f64; 4]>,
    pub bend_pt: Option<[f64; 2]>,
    pub leader_start_pt: Option<[f64; 2]>,
    pub problem: Option<String>,
}

#[derive(Clone)]
pub(crate) struct LabelContext {
    scene_id: SceneId,
    labels: Vec<TerrainLabel>,
    features: Vec<SceneFeature>,
    clipped: bool,
    pub(crate) obstacles: LabelObstacles,
}

impl LabelContext {
    pub(crate) fn has_labels(&self) -> bool {
        !self.labels.is_empty()
    }

    fn saved(&self) -> Vec<TerrainLabelReview> {
        let message = "The original feature is missing, hidden or changed. Review its link before using a leader.";
        self.labels
            .iter()
            .map(|label| TerrainLabelReview {
                id: Some(label.id.to_string()),
                feature_id: label.feature_id.to_string(),
                key: label.key.clone(),
                text: label.text.clone(),
                priority: label.priority,
                pinned: label.pinned,
                suppressed: label.suppressed,
                leader: label.leader,
                approved: false,
                visibility: Visibility::Unknown,
                anchor_m: label.anchor_m,
                anchor_pt: None,
                approved_anchor_pt: label.approved_anchor_pt,
                baseline_pt: label.baseline_pt,
                bounds_pt: None,
                bend_pt: label.bend_pt,
                leader_start_pt: None,
                problem: Some(message.to_owned()),
            })
            .collect()
    }
}

fn eligible(feature: &SceneFeature) -> bool {
    matches!(feature.role, SceneRole::Marker | SceneRole::Area)
        && feature.height == SceneHeight::Ground
}

/// Never relax general scene reads, transfers or publication. In a page
/// draft a broken label target may be omitted while its original lettering
/// stays available for repair. Never omit routes under this exception.
pub(super) fn held_features(project: &Project, scene: &Scene) -> BTreeSet<Uuid> {
    let mut held = BTreeSet::new();
    for page in &project.pages {
        for node in group::all_nodes(&page.items) {
            if let ArtKind::TerrainFrame {
                scene_id, labels, ..
            } = &node.kind
                && *scene_id == scene.id
            {
                held.extend(
                    labels
                        .iter()
                        .filter(|l| l.scene_id == scene.id)
                        .map(|l| l.feature_id),
                );
            }
        }
    }
    held.retain(|id| scene.features.iter().any(|f| f.id == *id && eligible(f)));
    held
}

pub(crate) fn capture_label_context(
    project: &Project,
    art: ArtId,
) -> Result<LabelContext, SessionError> {
    let Some(ArtKind::TerrainFrame {
        labels,
        scene_id,
        w,
        h,
        ..
    }) = project.art(art).map(|n| &n.kind)
    else {
        return Err(problem("/art_id", "type", "Choose a terrain frame."));
    };
    let features = project
        .scene(*scene_id)
        .map(|scene| {
            scene
                .features
                .iter()
                .filter(|f| eligible(f) && f.visible && !f.suppressed)
                .cloned()
                .collect()
        })
        .unwrap_or_default();
    Ok(LabelContext {
        scene_id: *scene_id,
        labels: labels.clone(),
        features,
        clipped: check_frame_clip(project, art, *w, *h).is_err(),
        obstacles: obstacles(project, art)?,
    })
}

pub(super) fn target(grid: &SceneSurface, f: &SceneFeature) -> Option<[f64; 2]> {
    let overlay = grid
        .features
        .iter()
        .find(|o| o.feature_id == f.id && o.color.a > 0 && o.height == SceneHeight::Ground)?;
    match &overlay.path {
        SourcePath::Point(p) => Some(*p),
        SourcePath::MultiPoint(p) => p.first().copied(),
        path => area_anchor(path),
    }
}

fn suggestion(feature: &SceneFeature, point: [f64; 2]) -> TerrainLabelReview {
    TerrainLabelReview {
        id: None,
        feature_id: feature.id.to_string(),
        key: feature.key.clone(),
        text: feature.key.chars().take(256).collect(),
        priority: 0,
        pinned: false,
        suppressed: false,
        leader: true,
        approved: false,
        visibility: Visibility::Unknown,
        anchor_m: point,
        anchor_pt: None,
        approved_anchor_pt: None,
        baseline_pt: None,
        bounds_pt: None,
        bend_pt: None,
        leader_start_pt: None,
        problem: None,
    }
}

pub(crate) fn review_labels(
    grid: &SceneSurface,
    pose: ScenePose,
    size_pt: [f64; 2],
    context: &LabelContext,
    control: &TerrainReadControl,
) -> Result<Vec<TerrainLabelReview>, SessionError> {
    control.check_cancelled()?;
    if grid.scene_id != context.scene_id.to_string() {
        return Err(problem(
            "/art_id",
            "source_changed",
            "Review the frame’s current scene.",
        ));
    }
    let mut rows = context.saved();
    let mut points = Vec::new();
    let mut indexes = Vec::new();
    for feature in &context.features {
        let Some(point) = target(grid, feature) else {
            continue;
        };
        // A replacement that reuses a name, key or position is still a
        // separate suggestion. It can never silently acquire the old text.
        let index = context
            .labels
            .iter()
            .position(|l| {
                l.scene_id == context.scene_id && l.matches_feature(feature) && l.anchor_m == point
            })
            .unwrap_or_else(|| {
                rows.push(suggestion(feature, point));
                rows.len() - 1
            });
        indexes.push(index);
        points.push(point);
    }
    // Solve the same physical film for approval, page, preflight and proof.
    // Rounding the two raster axes independently changes their aspect and
    // therefore the projected Y, even at a fixed camera and height.
    if grid.stride != 1 {
        for i in indexes {
            rows[i].problem = Some(
                "Reduce the scene crop to at most 2,048 native samples per side before reviewing labels."
                    .into(),
            );
        }
        solve_labels(&mut rows, &context.obstacles, control)?;
        return Ok(rows);
    }
    let samples = classify(grid, pose, size_pt, &points, control)?;
    for (index, sample) in indexes.into_iter().zip(samples) {
        let row = &mut rows[index];
        row.visibility = if context.clipped {
            Visibility::Unknown
        } else {
            sample.status
        };
        if !context.clipped
            && sample.status == Visibility::Clear
            && let Some(anchor) = sample.frame_px
        {
            row.anchor_pt = Some(anchor);
            row.problem = None;
            if let Some(saved) = context.labels.get(index) {
                row.approved = !row.suppressed
                    && row.leader
                    && saved.approved(context.scene_id, pose, size_pt, &grid.generation)
                    && saved
                        .approved_anchor_pt
                        .is_some_and(|p| same_point(p, anchor));
            }
        } else {
            row.problem = Some(if context.clipped {
                "Check page edges and remove any extra frame clip or mask before reviewing the leader.".into()
            } else {
                "The anchor is not clearly visible in this view. Review the camera or feature."
                    .into()
            });
        }
    }
    solve_labels(&mut rows, &context.obstacles, control)?;
    for row in &mut rows {
        row.approved &= row.problem.is_none() && row.leader_start_pt.is_some();
    }
    control.check_cancelled()?;
    Ok(rows)
}

fn same_point(a: [f64; 2], b: [f64; 2]) -> bool {
    (a[0] - b[0]).hypot(a[1] - b[1]) <= 1e-6
}
