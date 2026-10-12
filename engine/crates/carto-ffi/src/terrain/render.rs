//! Read-only canvas status. Native UI presents engine state; it does not infer
//! completion or replace requested quality with the quality of a retained image.
use crate::{Engine, EngineError};
use carto_session::terrain::TerrainQuality;
use carto_session::terrain_render::{TerrainRenderStage, TerrainRenderStatus};

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum TerrainRenderQualitySpec {
    Preview,
    Final,
}
impl From<TerrainQuality> for TerrainRenderQualitySpec {
    fn from(value: TerrainQuality) -> Self {
        match value {
            TerrainQuality::Preview => Self::Preview,
            TerrainQuality::Final => Self::Final,
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum TerrainRenderStageSpec {
    Idle,
    Queued,
    WaitingForCapacity,
    Preparing,
    Executing,
    Ready,
    Failed,
    Cancelled,
}
impl From<TerrainRenderStage> for TerrainRenderStageSpec {
    fn from(value: TerrainRenderStage) -> Self {
        match value {
            TerrainRenderStage::Idle => Self::Idle,
            TerrainRenderStage::Queued => Self::Queued,
            TerrainRenderStage::WaitingForCapacity => Self::WaitingForCapacity,
            TerrainRenderStage::Preparing => Self::Preparing,
            TerrainRenderStage::Executing => Self::Executing,
            TerrainRenderStage::Ready => Self::Ready,
            TerrainRenderStage::Failed => Self::Failed,
            TerrainRenderStage::Cancelled => Self::Cancelled,
        }
    }
}
#[derive(Debug, Clone, uniffi::Record)]
pub struct TerrainRenderStatusSpec {
    pub layer_id: String,
    pub generation: u64,
    pub request_id: String,
    pub quality: TerrainRenderQualitySpec,
    pub available_quality: Option<TerrainRenderQualitySpec>,
    pub displayed_quality: Option<TerrainRenderQualitySpec>,
    pub stage: TerrainRenderStageSpec,
    pub compatible_fallback: bool,
    pub diagnostic: Option<String>,
    /// Counts describe the latest compatible completed image, not the submitted
    /// frame or progress estimates.
    pub completed_windows: u64,
    pub cpu_nodes: u64,
    pub metal_nodes: u64,
    pub cache_hits: u64,
    pub fallback_reasons: Vec<String>,
}
impl From<TerrainRenderStatus> for TerrainRenderStatusSpec {
    fn from(value: TerrainRenderStatus) -> Self {
        let stats = value.statistics.as_ref();
        Self {
            layer_id: value.layer.to_string(),
            generation: value.generation,
            request_id: value.request_id,
            quality: value.quality.into(),
            available_quality: value.available_quality.map(Into::into),
            displayed_quality: value.displayed_quality.map(Into::into),
            stage: value.stage.into(),
            compatible_fallback: value.compatible_fallback,
            diagnostic: value.diagnostic,
            completed_windows: stats.map_or(0, |s| s.executed_windows),
            cpu_nodes: stats.map_or(0, |s| s.cpu_nodes),
            metal_nodes: stats.map_or(0, |s| s.metal_nodes),
            cache_hits: stats.map_or(0, |s| s.executor_cache_hits + s.window_cache_hits),
            fallback_reasons: stats
                .map_or_else(Vec::new, |s| s.fallback_reasons.as_slice().to_vec()),
        }
    }
}
#[uniffi::export]
impl Engine {
    pub fn cancel_terrain_render(
        &self,
        layer_id: String,
        request_id: String,
    ) -> Result<bool, EngineError> {
        self.with(|s| s.cancel_terrain_render(&layer_id, &request_id))
    }
    pub fn retry_terrain_render(
        &self,
        layer_id: String,
        request_id: String,
    ) -> Result<bool, EngineError> {
        self.with(|s| s.retry_terrain_render(&layer_id, &request_id))
    }

    pub fn terrain_render_status(&self) -> Result<Vec<TerrainRenderStatusSpec>, EngineError> {
        self.with(|s| {
            Ok(s.terrain_render_status()
                .into_iter()
                .map(Into::into)
                .collect())
        })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn final_pending_keeps_preview_quality_and_no_invented_completed_work() {
        let source = TerrainRenderStatus {
            layer: carto_session::terrain::MaskLayerId::new(),
            generation: 7,
            request_id: "test-request".into(),
            quality: TerrainQuality::Final,
            available_quality: Some(TerrainQuality::Preview),
            displayed_quality: Some(TerrainQuality::Preview),
            stage: TerrainRenderStage::Queued,
            compatible_fallback: true,
            diagnostic: None,
            statistics: None,
        };
        let status = TerrainRenderStatusSpec::from(source);
        assert_eq!(status.quality, TerrainRenderQualitySpec::Final);
        assert_eq!(
            status.displayed_quality,
            Some(TerrainRenderQualitySpec::Preview)
        );
        assert_eq!(status.stage, TerrainRenderStageSpec::Queued);
        assert!(status.compatible_fallback);
        assert_eq!(status.completed_windows, 0);
        assert!(status.fallback_reasons.is_empty());
    }
}
