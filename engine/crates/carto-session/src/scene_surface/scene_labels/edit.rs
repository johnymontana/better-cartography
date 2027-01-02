use super::{TerrainLabelRead, TerrainLabelReport, TerrainLabelReview, Visibility, same_point};
use crate::{ChangeOrigin, Session, SessionError, terrain_source::problem};
use carto_core::{
    ArtKind, art::terrain_frame::TerrainLabel, command::SetTerrainLabel, scene::Scene,
};
use carto_terrain::TerrainReadControl;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum TerrainLabelEdit {
    Pin {
        id: Option<String>,
        feature_id: String,
        text: String,
        priority: i32,
        baseline_pt: [f64; 2],
        bend_pt: Option<[f64; 2]>,
        leader: bool,
    },
    Approve {
        id: String,
        anchor_pt: [f64; 2],
    },
    Reset {
        id: String,
    },
    Relink {
        id: String,
        feature_id: String,
    },
    Suppress {
        id: String,
        suppressed: bool,
    },
    Detach {
        id: String,
    },
}

fn invalid(reason: impl Into<String>) -> SessionError {
    problem("/edit", "invalid", reason.into())
}

fn clear_approval(label: &mut TerrainLabel) {
    label.reviewed_pose = None;
    label.approved_anchor_pt = None;
}

impl TerrainLabelReport {
    fn fresh(&self, scene: &Scene, feature_id: &str) -> Result<TerrainLabel, SessionError> {
        let row = self
            .labels
            .iter()
            .find(|r| {
                r.id.is_none()
                    && r.feature_id == feature_id
                    && r.visibility == Visibility::Clear
                    && r.anchor_pt.is_some()
            })
            .ok_or_else(|| invalid("Choose a visible, unbound feature from this review."))?;
        let f = scene
            .features
            .iter()
            .find(|f| f.id.to_string() == feature_id)
            .ok_or_else(|| invalid("The selected feature has disappeared."))?;
        Ok(TerrainLabel {
            id: Uuid::new_v4(),
            scene_id: scene.id,
            feature_id: f.id,
            layer_id: f.layer,
            key_column: f.key_column.clone(),
            key: f.key.clone(),
            geometry_hash: f.geometry_hash.clone(),
            source_version: f.source_version.clone(),
            anchor_m: row.anchor_m,
            text: row.text.clone(),
            priority: row.priority,
            baseline_pt: None,
            pinned: false,
            suppressed: false,
            leader: row.leader,
            bend_pt: None,
            approved_anchor_pt: None,
            reviewed_pose: None,
            reviewed_size_pt: [self.width_pt, self.height_pt],
            reviewed_generation: scene.surface.generation.clone(),
        })
    }
    fn saved(&self, id: &str) -> Result<&TerrainLabelReview, SessionError> {
        self.labels
            .iter()
            .find(|r| r.id.as_deref() == Some(id))
            .ok_or_else(|| invalid("Choose a label on this frame."))
    }
}

impl Session {
    /// CLI / local capability entry point. Recreate the review under the
    /// supplied revision so no caller can supply an invented anchor.
    pub fn set_terrain_label(
        &mut self,
        art_id: &str,
        edit: TerrainLabelEdit,
        expected_revision: u64,
    ) -> Result<bool, SessionError> {
        let snapshot = self.snapshot_scene_labels(
            art_id,
            expected_revision,
            TerrainReadControl::new(crate::terrain_proof::PROOF_MEMORY_BYTES)?,
        )?;
        let read = self.finish_scene_labels(snapshot.prepare()?)?;
        self.set_terrain_label_from_review(&read, edit)
    }

    pub fn set_terrain_label_from_review(
        &mut self,
        read: &TerrainLabelRead,
        edit: TerrainLabelEdit,
    ) -> Result<bool, SessionError> {
        read.check(self)?;
        self.terrain_writable()?;
        let report = read.report();
        let frame = self.existing_art(&report.art_id)?;
        self.check_art_unlocked(frame)?;
        let Some(ArtKind::TerrainFrame {
            scene_id, labels, ..
        }) = self.project.art(frame).map(|n| &n.kind)
        else {
            return Err(invalid("Choose a terrain frame."));
        };
        let scene = || {
            self.project
                .scene(*scene_id)
                .ok_or_else(|| invalid("Repair the terrain scene link first."))
        };
        let existing = |id: &str| {
            labels
                .iter()
                .find(|l| l.id.to_string() == id)
                .cloned()
                .ok_or_else(|| invalid("Choose a label on this frame."))
        };
        let label = match edit {
            TerrainLabelEdit::Pin {
                id,
                feature_id,
                text,
                priority,
                baseline_pt,
                bend_pt,
                leader,
            } => {
                let mut label = match id {
                    Some(id) => existing(&id)?,
                    None => report.fresh(scene()?, &feature_id)?,
                };
                if label.feature_id.to_string() != feature_id {
                    return Err(invalid("Use Relink to change the label’s target."));
                }
                let before = label.clone();
                label.text = text;
                label.priority = priority;
                label.pinned = true;
                label.baseline_pt = Some(baseline_pt);
                label.bend_pt = bend_pt.filter(|_| leader);
                label.leader = leader;
                if before != label {
                    clear_approval(&mut label);
                }
                label
            }
            TerrainLabelEdit::Approve { id, anchor_pt } => {
                if self.active_agent_run().is_some() || self.change_origin() == ChangeOrigin::Agent
                {
                    return Err(invalid("Only the author can approve a leader endpoint."));
                }
                let mut label = existing(&id)?;
                let row = report.saved(&id)?;
                let anchor = row
                    .anchor_pt
                    .filter(|&p| {
                        same_point(p, anchor_pt)
                            && row.visibility == Visibility::Clear
                            && row.leader
                            && !row.suppressed
                            && row.problem.is_none()
                            && row.leader_start_pt.is_some()
                    })
                    .ok_or_else(|| {
                        invalid("Approve the exact endpoint of a clear, unobstructed leader.")
                    })?;
                label.reviewed_pose = Some(
                    self.terrain_frame(&report.art_id)?
                        .pose
                        .ok_or_else(|| invalid("Repair the terrain view first."))?,
                );
                label.approved_anchor_pt = Some(anchor);
                label.reviewed_size_pt = [report.width_pt, report.height_pt];
                label.reviewed_generation = scene()?.surface.generation.clone();
                label
            }
            TerrainLabelEdit::Reset { id } => {
                let mut label = existing(&id)?;
                label.pinned = false;
                label.baseline_pt = None;
                label.bend_pt = None;
                clear_approval(&mut label);
                label
            }
            TerrainLabelEdit::Relink { id, feature_id } => {
                let old = existing(&id)?;
                TerrainLabel {
                    id: old.id,
                    text: old.text,
                    priority: old.priority,
                    baseline_pt: old.baseline_pt,
                    pinned: old.pinned,
                    bend_pt: old.bend_pt,
                    suppressed: old.suppressed,
                    leader: old.leader,
                    ..report.fresh(scene()?, &feature_id)?
                }
            }
            TerrainLabelEdit::Suppress { id, suppressed } => {
                let mut label = existing(&id)?;
                label.suppressed = suppressed;
                label
            }
            TerrainLabelEdit::Detach { id } => {
                let old = existing(&id)?;
                let baseline = report
                    .saved(&id)?
                    .baseline_pt
                    .or(old.baseline_pt)
                    .ok_or_else(|| {
                        invalid("Pin the text before detaching a label without a position.")
                    })?;
                let command = SetTerrainLabel::detach(&self.project, frame, old.id, baseline)
                    .map_err(invalid)?;
                self.commit_scene_edit(Box::new(command))?;
                return Ok(true);
            }
        };
        let Some(command) =
            SetTerrainLabel::prepare(&self.project, frame, label).map_err(invalid)?
        else {
            return Ok(false);
        };
        self.commit_scene_edit(Box::new(command))?;
        Ok(true)
    }
}
