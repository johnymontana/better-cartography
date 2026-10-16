//! Prepare source invalidation before document/Stop admission. The publication
//! moves only bounded entry metadata; scheduler and native owners retire later.
use super::*;
use std::sync::MutexGuard;

struct Change {
    layer: LayerId,
    channel: PreviewChannel,
    diagnostic: Option<String>,
}
struct Retired {
    channel: PreviewChannel,
    _handle: Option<TerrainTaskHandle<Rendered>>,
    _ready: Option<Arc<TerrainTaskOutput<Rendered>>>,
    _error: Option<String>,
}
pub(crate) struct PreparedSourceInvalidation<'a> {
    controller: &'a TerrainSceneController,
    state: MutexGuard<'a, State>,
    changes: Vec<Change>,
    retired: Vec<Retired>,
}
pub(crate) struct PublishedSourceInvalidation<'a> {
    controller: &'a TerrainSceneController,
    _changes: Vec<Change>,
    retired: Vec<Retired>,
}
impl<'a> PreparedSourceInvalidation<'a> {
    /// The state lock and both vectors were acquired before admission. The
    /// controller admits at most MAX_LAYERS, so pushes cannot allocate here.
    pub(crate) fn publish(mut self) -> PublishedSourceInvalidation<'a> {
        for change in &mut self.changes {
            let entry = self
                .state
                .entries
                .get_mut(&change.layer)
                .expect("prepared invalidation holds its entry lock");
            self.retired.push(Retired {
                channel: std::mem::replace(&mut entry.channel, change.channel),
                _handle: entry.handle.take(),
                _ready: entry.ready.take(),
                _error: std::mem::replace(&mut entry.error, change.diagnostic.take()),
            });
            entry.prepared_invalid = true;
            entry.stale_model = true;
            entry.stale_dependencies = false;
            entry.generation = 0;
            entry.user_cancelled = false;
            entry.requested = None;
            entry.blocked_capacity_epoch = None;
            entry.blocked_resource_epoch = None;
            entry.submitted_quality = None;
            entry.submitted_image = None;
            entry.stage = if entry.error.is_some() {
                TerrainRenderStage::Failed
            } else {
                TerrainRenderStage::Idle
            };
            self.controller.changed(entry);
        }
        if !self.retired.is_empty() {
            self.controller.compatibility.fetch_add(1, Ordering::AcqRel);
        }
        drop(self.state);
        PublishedSourceInvalidation {
            controller: self.controller,
            _changes: self.changes,
            retired: self.retired,
        }
    }
}
impl PublishedSourceInvalidation<'_> {
    pub(crate) fn finish(self) {
        // Neither the document epoch nor the run publication gate is held.
        // Releasing channels can cancel native work and drop large images.
        for retired in &self.retired {
            let _ = self.controller.scheduler.release_channel(retired.channel);
        }
        self.controller.wake.notify_all();
    }
}
impl TerrainSceneController {
    pub(crate) fn prepare_verified_sources(
        &self,
        project: &Project,
        layer: LayerId,
        diagnostic: Option<&str>,
        dependency: Option<&carto_data::terrain::TerrainInputIdentity>,
    ) -> Result<PreparedSourceInvalidation<'_>> {
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.closed {
            return Err(TerrainReadError::Cancelled);
        }
        let mut changes = Vec::with_capacity(state.entries.len());
        let retired = Vec::with_capacity(state.entries.len());
        for (id, entry) in &state.entries {
            let selected = *id == layer;
            let mut shared = false;
            let mut unqualified = false;
            if !selected && let Some(dependency) = dependency {
                let Some(current) = project.layer(*id).and_then(|layer| match &layer.kind {
                    LayerKind::Terrain { document } => Some(document),
                    _ => None,
                }) else {
                    continue;
                };
                // A corrected/replaced layer is not governed by an obsolete
                // ready snapshot, even if its old source shared this failure.
                if !crate::terrain_assets::same_source_inputs(current, &entry.snapshot.document) {
                    continue;
                }
                shared = dependency_in_document(current, dependency);
                if !shared
                    && matches!(
                        dependency,
                        carto_data::terrain::TerrainInputIdentity::LocalFile { .. }
                    )
                {
                    let prepared = entry
                        .snapshot
                        .prepared
                        .lock()
                        .map_err(|_| invalid("terrain source cache poisoned"))?;
                    if let Some(prepared) = prepared.as_ref() {
                        shared = prepared.sources.manifests().iter().any(|manifest| {
                            manifest
                                .members
                                .iter()
                                .any(|member| dependency_in_member(member, dependency))
                        });
                    } else {
                        // An incomplete supported VRT inventory is unqualified
                        // pending work, never a diagnosed unrelated source.
                        unqualified = entry.ready.is_none()
                            && (entry.handle.is_some()
                                || matches!(
                                    entry.stage,
                                    TerrainRenderStage::Queued
                                        | TerrainRenderStage::Preparing
                                        | TerrainRenderStage::Executing
                                ));
                    }
                }
            }
            if selected || shared || unqualified {
                changes.push(Change {
                    layer: *id,
                    channel: PreviewChannel::unique()?,
                    diagnostic: if selected || shared {
                        diagnostic.map(str::to_owned)
                    } else {
                        None
                    },
                });
            }
        }
        Ok(PreparedSourceInvalidation {
            controller: self,
            state,
            changes,
            retired,
        })
    }

    #[cfg(test)]
    pub(crate) fn verified_sources(
        &self,
        project: &Project,
        layer: LayerId,
        diagnostic: Option<String>,
        dependency: Option<&carto_data::terrain::TerrainInputIdentity>,
    ) -> Result<()> {
        self.prepare_verified_sources(project, layer, diagnostic.as_deref(), dependency)?
            .publish()
            .finish();
        Ok(())
    }
}
