//! Prepare request control before run admission; retire native work afterward.
use super::*;
use std::sync::MutexGuard;

pub(super) struct PreparedRenderControl<'a> {
    controller: &'a TerrainSceneController,
    state: MutexGuard<'a, State>,
    layer: LayerId,
    next_channel: Option<PreviewChannel>,
    cancelled: bool,
}
pub(super) struct PublishedRenderControl<'a> {
    controller: &'a TerrainSceneController,
    retired: Option<(
        PreviewChannel,
        Option<TerrainTaskHandle<Rendered>>,
        Option<String>,
    )>,
}
impl<'a> PreparedRenderControl<'a> {
    pub(super) fn publish(mut self) -> PublishedRenderControl<'a> {
        let retired = self.next_channel.map(|channel| {
            let entry = self
                .state
                .entries
                .get_mut(&self.layer)
                .expect("prepared render control retains its entry lock");
            let retired = (entry.channel, entry.handle.take(), entry.error.take());
            entry.channel = channel;
            entry.generation = 0;
            entry.user_cancelled = self.cancelled;
            entry.blocked_capacity_epoch = None;
            entry.blocked_resource_epoch = None;
            entry.stage = if self.cancelled {
                TerrainRenderStage::Cancelled
            } else {
                TerrainRenderStage::Idle
            };
            if !self.cancelled {
                entry.requested = None;
            }
            self.controller.changed(entry);
            retired
        });
        drop(self.state);
        PublishedRenderControl {
            controller: self.controller,
            retired,
        }
    }
}
impl PublishedRenderControl<'_> {
    pub(super) fn changed(&self) -> bool {
        self.retired.is_some()
    }
    pub(super) fn finish(self) {
        if let Some((channel, _, _)) = &self.retired {
            let _ = self.controller.scheduler.release_channel(*channel);
            self.controller.wake.notify_all();
        }
        // Handles and diagnostics can own expensive drops; no run gate is held.
    }
}
impl TerrainSceneController {
    pub(super) fn prepare_user_cancelled(
        &self,
        layer: LayerId,
        expected: &str,
        cancelled: bool,
    ) -> Result<PreparedRenderControl<'_>> {
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.closed {
            return Err(TerrainReadError::Cancelled);
        }
        let entry = state
            .entries
            .get(&layer)
            .ok_or_else(|| invalid("terrain render request no longer exists"))?;
        if request_id(entry) != expected {
            return Err(invalid(
                "terrain render request changed; reload its current status",
            ));
        }
        let next_channel = if cancelled && entry.user_cancelled {
            None
        } else {
            Some(PreviewChannel::unique()?)
        };
        Ok(PreparedRenderControl {
            controller: self,
            state,
            layer,
            next_channel,
            cancelled,
        })
    }
}
