//! Keep the original source evidence on the engine side. Swift can present
//! a report and send a small edit, but cannot construct an approval receipt.
use crate::{Engine, EngineError, NativeEditAdmission, SceneVisibility, TerrainOperationControl};
use carto_session::scene_surface::scene_labels as session;
use std::sync::Arc;

#[derive(Clone, uniffi::Record)]
pub struct TerrainLabelReport {
    pub art_id: String,
    pub revision: u64,
    pub width_pt: f64,
    pub height_pt: f64,
    pub labels: Vec<TerrainLabelReview>,
}

#[derive(Clone, uniffi::Record)]
pub struct TerrainLabelReview {
    pub id: Option<String>,
    pub feature_id: String,
    pub key: String,
    pub text: String,
    pub priority: i32,
    pub pinned: bool,
    pub suppressed: bool,
    pub leader: bool,
    pub approved: bool,
    pub visibility: SceneVisibility,
    pub anchor_m: Vec<f64>,
    pub anchor_pt: Option<Vec<f64>>,
    pub approved_anchor_pt: Option<Vec<f64>>,
    pub baseline_pt: Option<Vec<f64>>,
    pub bounds_pt: Option<Vec<f64>>,
    pub bend_pt: Option<Vec<f64>>,
    pub leader_start_pt: Option<Vec<f64>>,
    pub problem: Option<String>,
}

impl From<&session::TerrainLabelReview> for TerrainLabelReview {
    fn from(r: &session::TerrainLabelReview) -> Self {
        Self {
            id: r.id.clone(),
            feature_id: r.feature_id.clone(),
            key: r.key.clone(),
            text: r.text.clone(),
            priority: r.priority,
            pinned: r.pinned,
            suppressed: r.suppressed,
            leader: r.leader,
            approved: r.approved,
            visibility: r.visibility.into(),
            anchor_m: r.anchor_m.into(),
            anchor_pt: r.anchor_pt.map(Into::into),
            approved_anchor_pt: r.approved_anchor_pt.map(Into::into),
            baseline_pt: r.baseline_pt.map(Into::into),
            bounds_pt: r.bounds_pt.map(Into::into),
            bend_pt: r.bend_pt.map(Into::into),
            leader_start_pt: r.leader_start_pt.map(Into::into),
            problem: r.problem.clone(),
        }
    }
}

#[derive(uniffi::Object)]
pub struct TerrainLabelRead {
    inner: session::TerrainLabelRead,
}

#[uniffi::export]
impl TerrainLabelRead {
    pub fn report(&self) -> TerrainLabelReport {
        let report = self.inner.report();
        TerrainLabelReport {
            art_id: report.art_id.clone(),
            revision: report.revision,
            width_pt: report.width_pt,
            height_pt: report.height_pt,
            labels: report.labels.iter().map(Into::into).collect(),
        }
    }
}

#[derive(Clone, uniffi::Enum)]
pub enum TerrainLabelEdit {
    Pin {
        id: Option<String>,
        feature_id: String,
        text: String,
        priority: i32,
        baseline_pt: Vec<f64>,
        bend_pt: Option<Vec<f64>>,
        leader: bool,
    },
    Approve {
        id: String,
        anchor_pt: Vec<f64>,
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

fn point(v: Vec<f64>) -> Result<[f64; 2], EngineError> {
    match v.as_slice() {
        &[x, y] if x.is_finite() && y.is_finite() => Ok([x, y]),
        _ => Err(EngineError::Failed(
            "Use exactly two finite frame coordinates in points.".into(),
        )),
    }
}

impl TryFrom<TerrainLabelEdit> for session::TerrainLabelEdit {
    type Error = EngineError;
    fn try_from(edit: TerrainLabelEdit) -> Result<Self, Self::Error> {
        use TerrainLabelEdit::*;
        Ok(match edit {
            Pin {
                id,
                feature_id,
                text,
                priority,
                baseline_pt,
                bend_pt,
                leader,
            } => Self::Pin {
                id,
                feature_id,
                text,
                priority,
                baseline_pt: point(baseline_pt)?,
                bend_pt: bend_pt.map(point).transpose()?,
                leader,
            },
            Approve { id, anchor_pt } => Self::Approve {
                id,
                anchor_pt: point(anchor_pt)?,
            },
            Reset { id } => Self::Reset { id },
            Relink { id, feature_id } => Self::Relink { id, feature_id },
            Suppress { id, suppressed } => Self::Suppress { id, suppressed },
            Detach { id } => Self::Detach { id },
        })
    }
}

#[uniffi::export]
impl Engine {
    pub fn review_terrain_labels(
        &self,
        art_id: String,
        expected_revision: u64,
        control: Arc<TerrainOperationControl>,
    ) -> Result<Arc<TerrainLabelRead>, EngineError> {
        let snapshot = self.with(|s| {
            s.snapshot_scene_labels(&art_id, expected_revision, control.control.clone())
        })?;
        let prepared = snapshot.prepare()?;
        let inner = self.with(|s| s.finish_scene_labels(prepared))?;
        Ok(Arc::new(TerrainLabelRead { inner }))
    }

    pub fn art_terrain_label_set(
        &self,
        admission: Arc<NativeEditAdmission>,
        read: Arc<TerrainLabelRead>,
        edit: TerrainLabelEdit,
    ) -> Result<bool, EngineError> {
        let edit = edit.try_into()?;
        self.with_native_edit(&admission, |s| {
            s.set_terrain_label_from_review(&read.inner, edit)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn approvals_require_one_exact_finite_point() {
        for anchor_pt in [vec![], vec![1.], vec![1., 2., 3.], vec![1., f64::NAN]] {
            let edit = TerrainLabelEdit::Approve {
                id: "label".into(),
                anchor_pt,
            };
            assert!(session::TerrainLabelEdit::try_from(edit).is_err());
        }
    }
}
