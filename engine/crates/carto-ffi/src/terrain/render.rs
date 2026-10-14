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

/// Elapsed wall-time aggregates. Source includes native read + processing warp;
/// warp includes the nested node/transfer spans. Never sum them as disjoint work.
#[derive(Debug, Clone, uniffi::Record)]
pub struct TerrainWarpTimingSpec {
    pub source_ns: u64,
    pub crop_ns: u64,
    pub node_wall_ns: u64,
    pub cpu_ns: u64,
    pub upload_ns: u64,
    pub gpu_ns: u64,
    pub readback_ns: u64,
    pub warp_ns: u64,
    pub saturated: bool,
}
impl From<carto_session::terrain_render::WarpTimings> for TerrainWarpTimingSpec {
    fn from(value: carto_session::terrain_render::WarpTimings) -> Self {
        Self {
            source_ns: value.source_ns,
            crop_ns: value.crop_ns,
            node_wall_ns: value.node_wall_ns,
            cpu_ns: value.cpu_ns,
            upload_ns: value.upload_ns,
            gpu_ns: value.gpu_ns,
            readback_ns: value.readback_ns,
            warp_ns: value.warp_ns,
            saturated: value.saturated,
        }
    }
}
#[derive(Debug, Clone, uniffi::Record)]
pub struct TerrainSubmittedImageSpec {
    pub layer_id: String,
    pub current_request_id: String,
    pub origin_request_id: Option<String>,
    pub requested_quality: TerrainRenderQualitySpec,
    pub image_quality: Option<TerrainRenderQualitySpec>,
    pub stage: TerrainRenderStageSpec,
    pub image_identity: Option<u64>,
    pub image_width: u32,
    pub image_height: u32,
    pub current_request_image: bool,
    pub request_age_ns: Option<u64>,
    pub queue_ns: Option<u64>,
    pub prepare_ns: Option<u64>,
    pub worker_ns: Option<u64>,
    pub timings: Option<TerrainWarpTimingSpec>,
    pub cpu_nodes: u64,
    pub metal_nodes: u64,
    pub cache_hits: u64,
    pub fallback_reasons: Vec<String>,
    pub omitted_fallback_reasons: u64,
}
#[derive(Debug, Clone, uniffi::Record)]
pub struct TerrainCanvasReportSpec {
    pub stale: bool,
    pub target_width: u32,
    pub target_height: u32,
    pub scene_query_ns: u64,
    pub render_submit_ns: u64,
    pub ledger_limit_bytes: u64,
    pub ledger_live_bytes: u64,
    pub ledger_high_water_bytes: u64,
    pub images: Vec<TerrainSubmittedImageSpec>,
}
impl From<carto_session::terrain_render::TerrainCanvasReport> for TerrainCanvasReportSpec {
    fn from(value: carto_session::terrain_render::TerrainCanvasReport) -> Self {
        let images = value
            .images
            .iter()
            .map(|image| TerrainSubmittedImageSpec {
                layer_id: image.layer.to_string(),
                current_request_id: format!(
                    "{:032x}:{:016x}",
                    image.current_channel, image.current_generation
                ),
                origin_request_id: image
                    .origin_channel
                    .zip(image.origin_generation)
                    .map(|(channel, generation)| format!("{channel:032x}:{generation:016x}")),
                requested_quality: image.requested_quality.into(),
                image_quality: image.image_quality.map(Into::into),
                stage: image.stage.into(),
                image_identity: image.image_identity,
                image_width: image.image_width,
                image_height: image.image_height,
                current_request_image: image.current_request_image,
                request_age_ns: image.request_age_ns,
                queue_ns: image.queue_ns,
                prepare_ns: image.prepare_ns,
                worker_ns: image.worker_ns,
                timings: image.statistics.as_ref().map(|stats| stats.timings.into()),
                cpu_nodes: image.statistics.as_ref().map_or(0, |stats| stats.cpu_nodes),
                metal_nodes: image
                    .statistics
                    .as_ref()
                    .map_or(0, |stats| stats.metal_nodes),
                fallback_reasons: image
                    .statistics
                    .as_ref()
                    .map_or_else(Vec::new, |stats| stats.fallback_reasons.as_slice().to_vec()),
                omitted_fallback_reasons: image
                    .statistics
                    .as_ref()
                    .map_or(0, |stats| stats.omitted_fallback_reasons),
                cache_hits: image.statistics.as_ref().map_or(0, |stats| {
                    stats
                        .executor_cache_hits
                        .saturating_add(stats.window_cache_hits)
                }),
            })
            .collect();
        Self {
            stale: value.stale,
            target_width: value.target_width,
            target_height: value.target_height,
            scene_query_ns: value.scene_query_ns,
            render_submit_ns: value.render_submit_ns,
            ledger_limit_bytes: value.ledger_limit_bytes,
            ledger_live_bytes: value.ledger_live_bytes,
            ledger_high_water_bytes: value.ledger_high_water_bytes,
            images,
        }
    }
}
#[uniffi::export]
impl Engine {
    /// Opt-in receipt for the same native renderer. No second rendering path.
    /// The caller supplies live Metal objects, as for render_into_texture.
    #[allow(clippy::too_many_arguments)]
    pub fn render_into_texture_with_report(
        &self,
        device: u64,
        queue: u64,
        texture: u64,
        width: u32,
        height: u32,
        scale: f64,
        extent: crate::ViewExtent,
        frame: crate::CanvasFrame,
    ) -> Result<TerrainCanvasReportSpec, EngineError> {
        let request = self.begin_native_frame();
        if device == 0 || queue == 0 || texture == 0 {
            return Err(EngineError::Failed("null Metal object".into()));
        }
        let handle = |p: u64| std::ptr::with_exposed_provenance::<std::ffi::c_void>(p as usize);
        let target = carto_session::MetalTarget {
            device: handle(device),
            queue: handle(queue),
            texture: handle(texture),
            width,
            height,
        };
        self.with(|session| {
            // SAFETY: the native caller retains the live Metal objects throughout this call.
            let result = unsafe {
                session.render_into_texture_with_report(&target, scale, extent.into(), frame.into())
            };
            self.finish_native_frame(request, result.as_ref().err());
            result.map(Into::into)
        })
    }
}
