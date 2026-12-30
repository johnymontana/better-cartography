//! Studio width previews retain the exact session-owned plan approved in
//! the inspector. The host cannot substitute a predicate at commit time.
use std::sync::Arc;

use crate::{Engine, EngineError, NativeEditAdmission};
use carto_session::stroke_width::{StrokeScope, StrokeWidthPlan};

#[derive(uniffi::Enum)]
pub enum StrokeTarget {
    Layer,
    ByName { name: String },
    Selection { ids: Vec<i64> },
}

#[derive(uniffi::Object)]
pub struct ReviewedStroke {
    plan: StrokeWidthPlan,
}

#[derive(uniffi::Record)]
pub struct StrokeWidthPreview {
    pub matched: i64,
    pub total: i64,
    pub key: String,
    pub expression: String,
    pub reviewed: Arc<ReviewedStroke>,
}

#[uniffi::export]
impl Engine {
    pub fn plan_stroke_width(
        &self,
        layer_id: String,
        revision: u64,
        rule: u32,
        pass: u32,
        target: StrokeTarget,
        width: f64,
    ) -> Result<StrokeWidthPreview, EngineError> {
        let scope = match target {
            StrokeTarget::Layer => StrokeScope::Layer,
            StrokeTarget::ByName { name } => StrokeScope::ByName(name),
            StrokeTarget::Selection { ids } => StrokeScope::Selected(ids),
        };
        self.with(|s| {
            let plan = s.plan_stroke_width(&layer_id, revision, rule, pass, scope, width)?;
            Ok(StrokeWidthPreview {
                matched: plan.matched,
                total: plan.total,
                key: plan.key.clone(),
                expression: plan.expression.clone(),
                reviewed: Arc::new(ReviewedStroke { plan }),
            })
        })
    }

    pub fn apply_stroke_width_native(
        &self,
        admission: Arc<NativeEditAdmission>,
        reviewed: Arc<ReviewedStroke>,
    ) -> Result<bool, EngineError> {
        self.with_native_edit(&admission, |s| s.apply_stroke_width(&reviewed.plan))
    }
}
