//! Bounded, opt-in receipt for the exact list submitted to the native renderer.
//! This is not a completion/status poll and does not change scheduling.
use super::*;
use carto_core::display_list::TerrainImageOrigin;
use std::time::Instant;

#[derive(Debug, Clone, Serialize)]
pub struct SubmittedTerrainImage {
    pub layer: LayerId,
    pub current_channel: u128,
    pub current_generation: u64,
    pub requested_quality: TerrainQuality,
    pub stage: TerrainRenderStage,
    pub image_identity: Option<u64>,
    pub image_quality: Option<TerrainQuality>,
    pub image_width: u32,
    pub image_height: u32,
    pub origin_channel: Option<u128>,
    pub origin_generation: Option<u64>,
    /// Sampled during the atomic render-with-report call. Native caller brackets
    /// that call to bound the cross-clock age-to-present conversion uncertainty.
    pub request_age_ns: Option<u64>,
    pub queue_ns: Option<u64>,
    pub prepare_ns: Option<u64>,
    pub worker_ns: Option<u64>,
    pub current_request_image: bool,
    /// Only present when these statistics belong to this exact submitted image.
    pub statistics: Option<WarpStats>,
}

#[derive(Debug, Serialize)]
pub struct TerrainCanvasReport {
    pub stale: bool,
    pub target_width: u32,
    pub target_height: u32,
    /// Cache/scene query elapsed on the caller; not background scene-build time.
    pub scene_query_ns: u64,
    /// Renderer submission CPU wall time; GPU completion/presentation is separate.
    pub render_submit_ns: u64,
    /// Process-shared ledger sampled during this report, including reporting
    /// metadata. High-water is cumulative; these are not process RSS.
    pub ledger_limit_bytes: u64,
    pub ledger_live_bytes: u64,
    pub ledger_high_water_bytes: u64,
    pub images: Vec<SubmittedTerrainImage>,
    #[serde(skip)]
    _metadata: Option<TerrainMemoryReservation>,
}
impl TerrainCanvasReport {
    pub(crate) fn empty(width: u32, height: u32) -> Self {
        Self {
            stale: false,
            target_width: width,
            target_height: height,
            scene_query_ns: 0,
            render_submit_ns: 0,
            ledger_limit_bytes: 0,
            ledger_live_bytes: 0,
            ledger_high_water_bytes: 0,
            images: Vec::new(),
            _metadata: None,
        }
    }
}

fn image_for<'a>(group: &'a Group, project: &Project, id: LayerId) -> Option<&'a ImageItem> {
    for item in &group.items {
        let Item::Group(child) = item else { continue };
        let child_id = child.id.as_ref().and_then(|id| id.parse::<LayerId>().ok());
        if child_id == Some(id) {
            return child.items.iter().find_map(|item| match item {
                Item::Image(image) if image.rgba.terrain_quality().is_some() => Some(image),
                _ => None,
            });
        }
        // Only layer/group structure; skip feature trees once their layer id
        // is present. A layer's generated terrain fragment is one ImageItem.
        if child_id
            .and_then(|id| project.layer(id))
            .is_some_and(|layer| matches!(layer.kind, LayerKind::Group { .. }))
            && let Some(found) = image_for(child, project, id)
        {
            return Some(found);
        }
    }
    None
}

impl TerrainSceneController {
    pub(crate) fn submitted_report(
        &self,
        project: &Project,
        list: &DisplayList,
        width: u32,
        height: u32,
    ) -> Result<TerrainCanvasReport> {
        let bytes = (MAX_LAYERS * size_of::<SubmittedTerrainImage>()) as u64;
        let metadata = self.scheduler.budget().control().reserve_bytes(bytes)?;
        let mut images = Vec::new();
        images
            .try_reserve_exact(MAX_LAYERS)
            .map_err(|error| TerrainReadError::AllocationFailed(error.to_string()))?;
        if images.capacity() * size_of::<SubmittedTerrainImage>() > bytes as usize {
            return Err(TerrainReadError::BudgetExceeded {
                requested: (images.capacity() * size_of::<SubmittedTerrainImage>()) as u64,
                available: bytes,
            });
        }
        let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        if state.entries.len() > MAX_LAYERS {
            return Err(invalid("terrain frame report exceeds its layer bound"));
        }
        let sampled_at = Instant::now();
        for (&layer, entry) in &state.entries {
            let image = image_for(&list.root, project, layer);
            let origin = image.and_then(|image| image.rgba.terrain_origin());
            let current = origin.is_some_and(|origin| {
                origin.channel == entry.channel.0
                    && origin.generation == entry.generation
                    && !entry.stale_model
                    && !entry.stale_dependencies
                    && entry.stage == TerrainRenderStage::Ready
                    && image.and_then(|image| image.rgba.terrain_quality())
                        == Some(entry.snapshot.quality)
            });
            let elapsed = |origin: TerrainImageOrigin| {
                sampled_at
                    .checked_duration_since(origin.requested_at)
                    .map(|age| age.as_nanos().min(u128::from(u64::MAX)) as u64)
            };
            images.push(SubmittedTerrainImage {
                layer,
                current_channel: entry.channel.0,
                current_generation: entry.generation,
                requested_quality: entry.snapshot.quality,
                stage: entry.stage,
                image_identity: image.map(|image| image.rgba.cache_identity()),
                image_quality: image.and_then(|image| image.rgba.terrain_quality()),
                image_width: image.map_or(0, |image| image.width),
                image_height: image.map_or(0, |image| image.height),
                origin_channel: origin.map(|origin| origin.channel),
                origin_generation: origin.map(|origin| origin.generation),
                request_age_ns: origin.and_then(elapsed),
                queue_ns: origin.map(|origin| origin.queue_ns),
                prepare_ns: origin.map(|origin| origin.prepare_ns),
                worker_ns: origin.map(|origin| origin.worker_ns),
                current_request_image: current,
                statistics: image.and_then(|image| {
                    entry
                        .ready
                        .as_ref()
                        .filter(|ready| {
                            ready.image.rgba.cache_identity() == image.rgba.cache_identity()
                        })
                        .map(|ready| ready.stats.clone())
                }),
            });
        }
        images.sort_by_key(|image| image.layer.0);
        Ok(TerrainCanvasReport {
            stale: false,
            target_width: width,
            target_height: height,
            scene_query_ns: 0,
            render_submit_ns: 0,
            ledger_limit_bytes: self.scheduler.budget().limit(),
            ledger_live_bytes: self.scheduler.budget().used_bytes(),
            ledger_high_water_bytes: self.scheduler.budget().peak_bytes(),
            images,
            _metadata: Some(metadata),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{authorable_setup, publish_synthetic};
    use super::*;

    #[test]
    fn submitted_old_image_keeps_origin_across_same_generation_channel_replacement() {
        let (_directory, session, controller, layer) = authorable_setup();
        controller
            .synchronize(&session, TerrainQuality::Final)
            .unwrap();
        publish_synthetic(&controller, layer, TerrainQuality::Final);
        let (channel, generation, mut image) = {
            let state = controller.state.lock().unwrap();
            let entry = &state.entries[&layer];
            (
                entry.channel,
                entry.generation,
                entry.ready.as_ref().unwrap().image.clone(),
            )
        };
        image.rgba = image.rgba.with_terrain_origin(TerrainImageOrigin {
            channel: channel.0,
            generation,
            requested_at: Instant::now(),
            queue_ns: 3,
            prepare_ns: 5,
            worker_ns: 11,
        });
        let identity = image.rgba.cache_identity();
        let mut list = DisplayList::default();
        list.root.push(Item::Group(Group {
            id: Some(layer.to_string()),
            items: vec![Item::Image(image)],
            ..Group::default()
        }));
        controller.record_submitted(&session.project, &list);
        let before = controller
            .submitted_report(&session.project, &list, 512, 512)
            .unwrap();
        assert!(before.images[0].current_request_image);
        assert_eq!(before.images[0].image_identity, Some(identity));
        assert_eq!(before.images[0].origin_channel, Some(channel.0));
        {
            let mut state = controller.state.lock().unwrap();
            let entry = state.entries.get_mut(&layer).unwrap();
            entry.channel = PreviewChannel::unique().unwrap();
            // Equal local generations do not identify the same request.
            entry.generation = generation;
            entry.stage = TerrainRenderStage::Ready;
        }
        let after = controller
            .submitted_report(&session.project, &list, 2048, 2048)
            .unwrap();
        assert!(!after.images[0].current_request_image);
        assert_eq!(after.images[0].origin_channel, Some(channel.0));
        assert_eq!(after.images[0].origin_generation, Some(generation));
        assert_eq!(after.images[0].image_identity, Some(identity));
        assert_eq!(
            after.images[0].image_width, 2,
            "native target size must not relabel small retained image"
        );
        assert_eq!(
            before.target_width, 512,
            "a frozen submitted report is immutable"
        );
        assert!(before.images[0].current_request_image);
        assert_eq!(before.images[0].worker_ns, Some(11));
    }

    #[test]
    fn no_submitted_pixels_has_no_fabricated_latency_and_releases_report_lease() {
        let (_directory, session, controller, _) = authorable_setup();
        controller
            .synchronize(&session, TerrainQuality::Final)
            .unwrap();
        let baseline = controller.scheduler.budget().used_bytes();
        let report = controller
            .submitted_report(&session.project, &DisplayList::default(), 512, 512)
            .unwrap();
        assert_eq!(report.images.len(), 1);
        assert!(report.images[0].request_age_ns.is_none());
        assert!(report.images[0].origin_channel.is_none());
        assert!(!report.images[0].current_request_image);
        assert!(controller.scheduler.budget().used_bytes() > baseline);
        drop(report);
        assert_eq!(controller.scheduler.budget().used_bytes(), baseline);
    }
}
