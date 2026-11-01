//! Immutable output orchestration. Every worker uses the existing shared job,
//! Final exporter and publication controller; none holds the live Session lock.
mod legacy;
use crate::capabilities::registry::Arguments;
use crate::capabilities::{OutputOptions, output_layout_value as layout_value};
use crate::map_export::{
    ExportCommitState, MapExportAllLayersBounds, MapExportBoundsCapture, MapExportCapture,
    MapExportControl, MapExportCoordinateContext, MapExportExtentMode, MapExportJob,
    PreparedMapExport,
};
use crate::{
    AgentRunControl, InvokeTransport, JobHandle, JobRecord, JobRequest, JobSpec, JobTicket,
    Outcome, Session, SessionError,
};
use serde_json::json;

/// Jobless extent inspection, with all SQL/native source work on the worker.
pub struct ExtentInvocation {
    capture: MapExportBoundsCapture,
    target: ExtentTarget,
}
pub struct PreparedExtentInvocation {
    bounds: MapExportAllLayersBounds,
    target: ExtentTarget,
}
struct ExtentTarget {
    id: &'static str,
    arguments: serde_json::Value,
    revision: u64,
    document_id: String,
    control: MapExportControl,
    agent: Option<AgentRunControl>,
    _cancel: Option<crate::agent_control::AgentReadCancellationLease>,
    approval_id: Option<String>,
}
impl ExtentTarget {
    fn fail(&self, error: SessionError) -> InvokeTransport {
        if self.control.terrain().check_cancelled().is_err()
            || self.agent.as_ref().is_some_and(AgentRunControl::is_stopped)
        {
            return Outcome::Cancelled { job_id: None }.into();
        }
        crate::invoke::outcome_of_error(
            crate::capabilities::find(self.id).expect("validated extent row"),
            &self.arguments,
            error,
        )
        .into()
    }
}
fn extent_result(extent: crate::Bbox, revision: u64) -> InvokeTransport {
    Outcome::Success {
        revision,
        result: json!(extent),
        summary: "Resolved export extent; map unchanged".into(),
    }
    .into()
}
pub(crate) fn prepare_extent(
    s: &mut Session,
    id: &'static str,
    a: &mut Arguments,
) -> Result<crate::PreparedInvocation, SessionError> {
    let (mode, explicit) = crate::capabilities::output_extent(a)?;
    let context = s.map_export_coordinate_context()?;
    if mode != MapExportExtentMode::AllLayers {
        let extent = s.validate_map_export_extent(&context, mode, explicit)?;
        if let Some(id) = a.approval_id() {
            s.approvals.consume(id);
        }
        return Ok(crate::PreparedInvocation::Complete(extent_result(
            extent,
            s.revision(),
        )));
    }
    let control = MapExportControl::new()?;
    if let Some(outcome) = network_denial(s, id, None, true, control.terrain())? {
        return Ok(crate::PreparedInvocation::Complete(outcome.into()));
    }
    let agent = s.active_agent_run();
    let cancel = agent
        .as_ref()
        .map(|agent| agent.track_read_cancellation(control.terrain().cancellation_token()))
        .transpose()?;
    let capture = s.capture_map_export_all_layers_bounds(&context, &control)?;
    Ok(crate::PreparedInvocation::Extent(Box::new(
        ExtentInvocation {
            capture,
            target: ExtentTarget {
                id,
                arguments: serde_json::Value::Object(a.values().clone()),
                revision: s.revision(),
                document_id: s.document_id().to_string(),
                control,
                agent,
                _cancel: cancel,
                approval_id: a.approval_id().map(str::to_owned),
            },
        },
    )))
}
impl ExtentInvocation {
    pub fn prepare(self) -> Result<PreparedExtentInvocation, InvokeTransport> {
        match self.capture.prepare() {
            Ok(bounds) => Ok(PreparedExtentInvocation {
                bounds,
                target: self.target,
            }),
            Err(error) => Err(self.target.fail(error)),
        }
    }
}
impl Session {
    pub fn finish_extent_invocation(
        &mut self,
        prepared: PreparedExtentInvocation,
    ) -> InvokeTransport {
        let target = prepared.target;
        if let Some(agent) = &target.agent
            && let Err(outcome) = self.check_agent_control(agent, target.id)
        {
            return outcome.into();
        }
        if target.control.terrain().check_cancelled().is_err() {
            return Outcome::Cancelled { job_id: None }.into();
        }
        if self.document_id().to_string() != target.document_id {
            return Outcome::Denied {
                diagnostic: None,
                reason_code: "host.document_closed_or_replaced".into(),
                scope: target.id.into(),
            }
            .into();
        }
        if self.revision() != target.revision {
            return Outcome::StaleRevision {
                expected: target.revision,
                actual: self.revision(),
            }
            .into();
        }
        let extent = (|| {
            let bounds = self.finish_map_export_all_layers_bounds(prepared.bounds)?;
            self.validate_map_export_extent(
                &bounds.context,
                MapExportExtentMode::AllLayers,
                bounds.extent,
            )
        })();
        match extent {
            Ok(extent) => {
                if let Some(id) = &target.approval_id {
                    self.approvals.consume(id);
                }
                extent_result(extent, target.revision)
            }
            Err(error) => target.fail(error),
        }
    }
    pub(crate) fn complete_extent_inline(
        &mut self,
        invocation: crate::PreparedInvocation,
    ) -> InvokeTransport {
        match invocation {
            crate::PreparedInvocation::Complete(value) => value,
            crate::PreparedInvocation::Extent(invocation) => match invocation.prepare() {
                Ok(prepared) => self.finish_extent_invocation(prepared),
                Err(outcome) => outcome,
            },
            _ => unreachable!(),
        }
    }
}

pub struct OutputInvocation {
    work: OutputCapture,
    target: OutputTarget,
}
enum OutputCapture {
    Bounds(Box<MapExportBoundsCapture>),
    Map(Box<MapExportCapture>),
    Legacy(Box<legacy::Capture>),
}
pub struct PreparedOutputInvocation {
    work: PreparedOutput,
    target: OutputTarget,
}
enum PreparedOutput {
    Bounds(Box<MapExportAllLayersBounds>),
    Map(Box<PreparedMapExport>),
    Legacy(Box<legacy::Prepared>),
}
pub enum OutputAdvance {
    Capture(Box<OutputInvocation>),
    Ready(Box<OutputWorker>),
}
pub struct OutputWorker {
    job: OutputJob,
    target: OutputTarget,
}
enum OutputJob {
    Map(Box<MapExportJob>),
    Legacy(Box<legacy::Job>),
}
struct OutputTarget {
    id: &'static str,
    options: OutputOptions,
    context: MapExportCoordinateContext,
    revision: u64,
    document_id: String,
    registry: std::sync::Arc<crate::JobRegistry>,
    control: MapExportControl,
    agent: Option<AgentRunControl>,
    binding: Option<crate::publication::AgentExportBinding>,
    // The handle stays here only while measuring all-layer bounds; capture then
    // owns it through actual encoding/publication and physical completion.
    handle: Option<JobHandle>,
    job_id: String,
    _cancel: Option<crate::agent_control::AgentReadCancellationLease>,
    approval_id: Option<String>,
}
fn existing(record: JobRecord, revision: u64) -> InvokeTransport {
    Outcome::Success {
        revision,
        summary: format!(
            "Existing job {} is {}; no output was retried",
            record.id,
            record.state.as_str()
        ),
        result: serde_json::to_value(record).expect("job record serializes"),
    }
    .into()
}
impl OutputTarget {
    fn check(&self, s: &Session) -> Result<(), Outcome> {
        if let Some(agent) = &self.agent {
            s.check_agent_control(agent, self.id)?;
        }
        if self.control.terrain().check_cancelled().is_err() {
            return Err(Outcome::Cancelled {
                job_id: Some(self.job_id.clone()),
            });
        }
        if s.document_id().to_string() != self.document_id || !s.jobs.same_registry(&self.registry)
        {
            return Err(Outcome::Denied {
                diagnostic: None,
                reason_code: "host.document_closed_or_replaced".into(),
                scope: self.id.into(),
            });
        }
        if s.revision() != self.revision {
            return Err(Outcome::StaleRevision {
                expected: self.revision,
                actual: s.revision(),
            });
        }
        Ok(())
    }
    fn fail(mut self, error: SessionError) -> InvokeTransport {
        let cancelled = matches!(error, SessionError::Cancelled)
            || self.control.terrain().check_cancelled().is_err()
            || self.agent.as_ref().is_some_and(AgentRunControl::is_stopped);
        let message = error.to_string();
        let timing = serde_json::json!({"timings":self.control.timings()});
        if let Some(handle) = self.handle.take() {
            let _ = handle.finish::<()>(
                Err(if cancelled {
                    SessionError::Cancelled
                } else {
                    error
                }),
                Vec::new(),
                Some(timing),
            );
        }
        if cancelled {
            Outcome::Cancelled {
                job_id: Some(self.job_id),
            }
            .into()
        } else {
            Outcome::Failed { message }.into()
        }
    }
    fn capture(mut self, s: &Session) -> Result<OutputInvocation, InvokeTransport> {
        let extent = match s.validate_map_export_extent(
            &self.context,
            self.options.mode,
            self.options.options.extent,
        ) {
            Ok(v) => v,
            Err(e) => return Err(self.fail(e)),
        };
        self.options.options.extent = Some(extent);
        if !s.has_terrain_layers()
            && (matches!(
                self.options.options.format,
                crate::map_export::MapExportFormat::Raster { .. }
            ) || self.options.legacy_svg_size.is_some())
        {
            return match legacy::Capture::new(
                s,
                self.options.options,
                self.options.legacy_svg_size,
                &self.control,
                self.binding.clone(),
            ) {
                Ok(capture) => Ok(OutputInvocation {
                    work: OutputCapture::Legacy(Box::new(capture)),
                    target: self,
                }),
                Err(error) => Err(self.fail(error)),
            };
        }
        let handle = self.handle.take().expect("one captured job owner");
        match s.capture_map_export_attached(
            self.options.options,
            &self.control,
            &self.context,
            self.options.mode,
            handle,
            self.binding.clone(),
        ) {
            Ok(capture) => {
                let capture = if matches!(
                    self.id,
                    "export.raster_remote.run" | "export.svg_remote.run"
                ) {
                    capture
                } else {
                    capture.with_url_resolver(crate::terrain::local_only_url_resolver())
                };
                Ok(OutputInvocation {
                    work: OutputCapture::Map(Box::new(capture)),
                    target: self,
                })
            }
            Err(e) => Err(self.fail(e)),
        }
    }
}
/// Local output rows resolve no remote source implicitly while satisfying a
/// file-write approval. Explicit network-capable variants carry both gates.
/// Terrain uses the shared bounded descriptor validator and the caller's actual
/// cancellation/resource control. Workers retain the rejecting resolver too,
/// because a linked descriptor can change after this preflight.
pub(crate) fn network_denial(
    s: &Session,
    id: &str,
    selected: Option<carto_core::LayerId>,
    all_bounds: bool,
    control: &carto_terrain::TerrainReadControl,
) -> Result<Option<Outcome>, SessionError> {
    if matches!(
        id,
        "export.raster_remote.run"
            | "export.svg_remote.run"
            | "render.png_remote.render"
            | "render.svg_remote.render"
            | "export.extent_remote.check"
    ) {
        return Ok(None);
    }
    let agent = s.active_agent_run();
    let _cancel = agent
        .as_ref()
        .map(|agent| agent.track_read_cancellation(control.cancellation_token()))
        .transpose()?;
    fn remote_text(value: &str) -> bool {
        value.contains("://") || value.starts_with("/vsi")
    }
    fn remote(
        s: &Session,
        layers: &[carto_core::Layer],
        all_bounds: bool,
        control: &carto_terrain::TerrainReadControl,
    ) -> Result<bool, SessionError> {
        use carto_core::{LayerKind, RasterSource, VectorSource};
        for layer in layers.iter().filter(|layer| all_bounds || layer.visible) {
            control.check_cancelled()?;
            let needs_network = match &layer.kind {
                LayerKind::Group { children } => remote(s, children, all_bounds, control)?,
                LayerKind::Terrain { .. } => {
                    match s.validate_local_terrain_input(&layer.id.to_string(), control) {
                        Ok(()) => false,
                        Err(error) if crate::terrain::is_remote_refusal(&error) => true,
                        Err(error) => return Err(error),
                    }
                }
                LayerKind::Raster { source, .. } => match source {
                    // A managed raster (a STAC composite, #347) is an
                    // engine-written GeoTIFF in the package, opened GTiff-only
                    // (`RasterReader::open_source`), so it names no further
                    // source: local, as offline readiness says.
                    RasterSource::File {
                        managed: Some(_), ..
                    } => false,
                    // Generic GDAL files can expand VRT/driver control metadata even
                    // under an image suffix. Only explicitly network-authorized
                    // variants may use that unrestricted native source path.
                    RasterSource::File { .. } => true,
                    RasterSource::Pmtiles { path_or_url, .. } => remote_text(path_or_url),
                    RasterSource::Xyz { .. } => true,
                    // A live WMS/WMTS link (#348) reads its service.
                    RasterSource::OgcService { .. } => true,
                },
                LayerKind::Vector {
                    source: VectorSource::File { path, .. },
                    ..
                } => remote_text(&path.to_string_lossy()),
                LayerKind::Vector {
                    source: VectorSource::Tiles { url, .. },
                    ..
                } => match url {
                    carto_core::TileUrl::Xyz(_) => true,
                    carto_core::TileUrl::Pmtiles(path) => remote_text(path),
                },
                LayerKind::Vector { .. } => false,
            };
            if needs_network {
                return Ok(true);
            }
        }
        Ok(false)
    }
    let needs_network = if let Some(selected) = selected.filter(|_| !all_bounds) {
        if let Some(layer) = s.project.layer(selected)
            && matches!(layer.kind, carto_core::LayerKind::Terrain { .. })
        {
            remote(s, std::slice::from_ref(layer), true, control)?
        } else {
            false
        }
    } else {
        remote(s, &s.project.layers, all_bounds, control)?
    };
    Ok(needs_network.then(|| {
        let operation=match id {
            "render.png.render"=>"render.png_remote.render",
            "render.svg.render"=>"render.svg_remote.render",
            "export.svg.run"=>"export.svg_remote.run",
            "export.extent.check"=>"export.extent_remote.check",
            _=>"export.raster_remote.run",
        };
        Outcome::problem("/operation_id","network_authority_required",format!("These sources need the network-capable {operation} operation: remote tile sources may fetch missing tiles, and generic GDAL sources may follow external dependencies even when their filenames are local. It requests explicit network authorization and, for output, the exact destination. This local-authority call opened no remote source."))
    }))
}

/// Called only after the ordinary dispatcher has schema/policy/revision-gated
/// the exact request. Arguments never provide a controller or registry.
pub(crate) fn prepare(
    s: &Session,
    id: &'static str,
    a: &mut Arguments,
) -> Result<crate::PreparedInvocation, SessionError> {
    let options = crate::capabilities::output_options(a, id)?;
    let request = JobRequest {
        idempotency_key: a.idempotency_key().map(str::to_owned),
        label: None,
    };
    if let Some(record) = s.existing_job(&request) {
        return Ok(crate::PreparedInvocation::Complete(existing(
            record,
            s.revision(),
        )));
    }
    let control = MapExportControl::new()?;
    if let Some(outcome) = network_denial(
        s,
        id,
        options.options.terrain_layer,
        options.mode == MapExportExtentMode::AllLayers,
        control.terrain(),
    )? {
        return Ok(crate::PreparedInvocation::Complete(outcome.into()));
    }
    if s.project.view.rotation_deg != 0. {
        return Err(SessionError::Other("Export of a rotated map is not supported yet (#171); set map rotation to 0° before exporting".into()));
    }
    control.enable_timings()?;
    let agent = s.active_agent_run();
    let cancel = agent
        .as_ref()
        .map(|c| c.track_read_cancellation(control.terrain().cancellation_token()))
        .transpose()?;
    let token = control.clone();
    let handle =
        match s.register_job(JobSpec::export(id, request).on_cancel(move || token.cancel()))? {
            JobTicket::Existing(record) => {
                return Ok(crate::PreparedInvocation::Complete(existing(
                    record,
                    s.revision(),
                )));
            }
            JobTicket::New(handle) => handle,
        };
    let job_id = handle.id().as_str().to_owned();
    let context = match s.map_export_coordinate_context() {
        Ok(v) => v,
        Err(e) => return handle.finish(Err(e), Vec::new(), None),
    };
    let target = OutputTarget {
        id,
        options,
        context,
        revision: s.revision(),
        document_id: s.document_id().to_string(),
        registry: s.jobs.clone(),
        control,
        agent,
        binding: s.agent_export_binding(),
        handle: Some(handle),
        job_id,
        _cancel: cancel,
        approval_id: a.approval_id().map(str::to_owned),
    };
    let invocation = if target.options.mode == MapExportExtentMode::AllLayers {
        match s.capture_map_export_all_layers_bounds(&target.context, &target.control) {
            Ok(bounds) => OutputInvocation {
                work: OutputCapture::Bounds(Box::new(bounds)),
                target,
            },
            Err(e) => return Ok(crate::PreparedInvocation::Complete(target.fail(e))),
        }
    } else {
        match target.capture(s) {
            Ok(v) => v,
            Err(e) => return Ok(crate::PreparedInvocation::Complete(e)),
        }
    };
    Ok(crate::PreparedInvocation::Output(Box::new(invocation)))
}
impl OutputInvocation {
    pub fn prepare(self) -> Result<PreparedOutputInvocation, InvokeTransport> {
        if let Some(handle) = &self.target.handle {
            if let Err(e) = handle.start_unless_cancelled(&|| {
                self.target.control.terrain().check_cancelled().is_err()
            }) {
                return Err(self.target.fail(e));
            }
            handle.progress("extent", 0, None);
        }
        let result = match self.work {
            OutputCapture::Bounds(bounds) => bounds
                .prepare()
                .map(|p| PreparedOutput::Bounds(Box::new(p))),
            OutputCapture::Map(capture) => {
                capture.prepare().map(|p| PreparedOutput::Map(Box::new(p)))
            }
            OutputCapture::Legacy(capture) => capture
                .prepare()
                .map(|p| PreparedOutput::Legacy(Box::new(p))),
        };
        match result {
            Ok(work) => Ok(PreparedOutputInvocation {
                work,
                target: self.target,
            }),
            Err(e) => Err(self.target.fail(e)),
        }
    }
}
impl Session {
    pub fn finish_output_preparation(
        &mut self,
        prepared: PreparedOutputInvocation,
    ) -> Result<OutputAdvance, InvokeTransport> {
        let mut target = prepared.target;
        if let Err(outcome) = target.check(self) {
            // Dropping an unissued capture/handle cannot turn this refusal into
            // an issued effect. Cancel the exact controller before physical drop.
            target.control.cancel();
            match prepared.work {
                PreparedOutput::Map(value) => value.abort(SessionError::Cancelled),
                other => drop(other),
            }
            // Preparation has physically returned and its payload is gone.
            // Settle the remaining bounds/legacy owner before reporting refusal.
            let _ = target.fail(SessionError::Cancelled);
            return Err(outcome.into());
        }
        match prepared.work {
            PreparedOutput::Bounds(bounds) => {
                let bounds = match self.finish_map_export_all_layers_bounds(*bounds) {
                    Ok(v) => v,
                    Err(e) => return Err(target.fail(e)),
                };
                target.context = bounds.context;
                target.options.options.extent = bounds.extent;
                target
                    .capture(self)
                    .map(|v| OutputAdvance::Capture(Box::new(v)))
            }
            PreparedOutput::Legacy(prepared) => {
                if let Err(error) = prepared.source.check(self) {
                    drop(prepared);
                    return Err(target.fail(error));
                }
                if let Some(id) = &target.approval_id {
                    self.approvals.consume(id);
                }
                Ok(OutputAdvance::Ready(Box::new(OutputWorker {
                    job: OutputJob::Legacy(Box::new(prepared.job)),
                    target,
                })))
            }
            PreparedOutput::Map(prepared) => {
                let job = match self.finish_map_export(*prepared) {
                    Ok(job) => job,
                    Err(e) => return Err(target.fail(e)),
                };
                // Consume the exact approved call before leaving the live lock.
                // The worker retains the engine-issued run/registry binding.
                if let Some(id) = &target.approval_id {
                    self.approvals.consume(id);
                }
                Ok(OutputAdvance::Ready(Box::new(OutputWorker {
                    job: OutputJob::Map(Box::new(job)),
                    target,
                })))
            }
        }
    }
    pub(crate) fn complete_output_inline(
        &mut self,
        invocation: crate::PreparedInvocation,
    ) -> InvokeTransport {
        let mut invocation = match invocation {
            crate::PreparedInvocation::Complete(v) => return v,
            crate::PreparedInvocation::Output(v) => v,
            _ => unreachable!(),
        };
        loop {
            let prepared = match invocation.prepare() {
                Ok(v) => v,
                Err(v) => return v,
            };
            match self.finish_output_preparation(prepared) {
                Ok(OutputAdvance::Capture(v)) => invocation = v,
                Ok(OutputAdvance::Ready(v)) => return v.run(),
                Err(v) => return v,
            }
        }
    }
}
impl OutputWorker {
    pub fn run(mut self) -> InvokeTransport {
        let result = match self.job {
            OutputJob::Map(job) => job.run(&self.target.options.path, &mut |_| true),
            OutputJob::Legacy(job) => job.run(
                &self.target.options.path,
                self.target.handle.take().expect("legacy job owner"),
            ),
        };
        let record = self.target.registry.record(&self.target.job_id);
        let mut value = layout_value(&result.layout);
        value["job_id"] = json!(self.target.job_id);
        value["files"] = json!(result.publication.files);
        value["commit_state"] = json!(result.publication.state);
        value["diagnostic"] = json!(result.publication.diagnostic);
        value["recovery_directory"] = json!(result.publication.recovery_directory);
        value["warnings"] = json!(result.warnings);
        value["terrain_color_bits"] = json!(result.terrain_color_bits);
        value["file_effect_undoable"] = json!(false);
        value["job"] = json!(record);
        if result.publication.state != ExportCommitState::Committed {
            return if result.cancelled {
                Outcome::Cancelled {
                    job_id: Some(self.target.job_id),
                }
                .into()
            } else {
                Outcome::Failed { message: format!("Export job {}: {}. Registry state {:?}; inspect its outputs/recovery before using a new key", self.target.job_id, result.publication.diagnostic.as_deref().unwrap_or("not committed"), result.publication.state) }.into()
            };
        }
        let summary=match result.publication.state{
            ExportCommitState::Committed=>format!("Published {} file(s); map Undo does not restore overwritten files",result.publication.files.len()),
            ExportCommitState::Uncommitted if result.cancelled=>"Export cancelled before publication; no files published".into(),
            ExportCommitState::Uncommitted=>"Export failed before publication; no files published".into(),
            ExportCommitState::RecoveryRequired=>"Export effect is uncertain; inspect retained recovery and actual outputs before retrying".into(),
        };
        // A committed external write stays factual even if Stop/edit/replacement
        // races after issue. The registry's physical result is authoritative.
        Outcome::Success {
            revision: self.target.revision,
            result: value,
            summary,
        }
        .into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capabilities::conformance;
    use crate::{InvokeRequest, JobState, PreparedInvocation};
    #[test]
    fn output_controlled_registry_cancel_keeps_exact_physical_owner_and_never_writes() {
        for operation in ["job.registry.cancel", "export.job.cancel"] {
            let (mut s, dir, _) = conformance::session_with_layer();
            let path = dir.path().join("retained.png");
            std::fs::write(&path, b"prior image").unwrap();
            let before = s.project_json().unwrap();
            let revision = s.revision();
            let control = s.begin_agent_run(&s.document_id().to_string()).unwrap();
            let invocation = prepare(&mut s, &control, &path, "controlled-cancel");
            let job_id = invocation.target.job_id.clone();
            let prepared = invocation
                .prepare()
                .unwrap_or_else(|value| panic!("{}", value.to_json()));
            let args = json!({"document_id":s.document_id().to_string(),"registry_id":s.jobs().registry_id(),"job_id":job_id});
            let mut wrong = args.clone();
            wrong["registry_id"] = json!(uuid::Uuid::new_v4().to_string());
            assert!(matches!(
                s.invoke_agent_controlled(&control, InvokeRequest::new(operation, wrong)),
                Outcome::ValidationError { .. }
            ));
            assert_eq!(s.job_record(&job_id).unwrap().state, JobState::Running);
            assert!(
                matches!(s.invoke_agent_controlled(&control,InvokeRequest::new(operation,args.clone())),Outcome::Success{result,..} if result==json!(true))
            );
            assert_eq!(s.job_record(&job_id).unwrap().state, JobState::Cancelling);
            assert!(
                s.jobs()
                    .retirement_snapshot()
                    .physical_live_job_ids
                    .contains(&job_id)
            );
            assert!(
                matches!(s.finish_output_preparation(prepared),Err(value) if matches!(value.outcome(),Outcome::Cancelled{job_id:Some(id)} if id==&job_id))
            );
            assert_eq!(s.job_record(&job_id).unwrap().state, JobState::Cancelled);
            assert!(
                !s.jobs()
                    .retirement_snapshot()
                    .physical_live_job_ids
                    .contains(&job_id)
            );
            assert!(
                matches!(s.invoke_agent_controlled(&control,InvokeRequest::new(operation,args)),Outcome::Success{result,..} if result==json!(false))
            );
            assert_eq!(std::fs::read(&path).unwrap(), b"prior image");
            assert_eq!(s.project_json().unwrap(), before);
            assert_eq!(s.revision(), revision);
        }
    }
    /// #895 turns map frames, not the main map view: a rotated
    /// `project.view` still refuses map export as before (#898 owns it), and
    /// writes nothing; turning a frame leaves `project.view.rotation_deg`.
    #[test]
    fn a_rotated_map_view_still_refuses_export_and_a_turned_frame_leaves_it() {
        let (mut s, dir, _) = conformance::session_with_layer();
        let page = s
            .add_page(crate::PageSpec {
                name: None,
                size_pt: carto_core::art::PageSize::A4.size_pt(false),
                margins_pt: None,
                bleed_pt: None,
                index: None,
            })
            .unwrap()
            .id
            .to_string();
        let frame = s
            .add_frame(
                &page,
                crate::FrameSpec {
                    name: None,
                    at_pt: None,
                    size_pt: None,
                    center: None,
                    scale_denominator: None,
                    rotation_deg: Some(30.0),
                    clip: None,
                    fill: None,
                    stroke: None,
                    stroke_width_pt: None,
                    index: None,
                },
            )
            .unwrap();
        let carto_core::art::ArtKind::Frame { view, .. } = &frame.node.kind else {
            panic!()
        };
        assert_eq!(view.rotation_deg, 30.0);
        assert_eq!(
            s.project.view.rotation_deg, 0.0,
            "the map view is not turned"
        );
        s.project.view.rotation_deg = 30.0;
        let path = dir.path().join("rotated.png");
        let outcome = conformance::invoke_approved(
            &mut s,
            InvokeRequest::new(
                "export.raster.run",
                json!({"path": path, "format": "png", "width": 64, "height": 64}),
            ),
        );
        let text = outcome.to_json().to_string();
        assert!(text.contains("rotated map is not supported yet"), "{text}");
        assert!(!path.exists());
    }
    #[test]
    fn output_extent_worker_is_jobless_cancelled_and_exact_revision_bound() {
        let (mut s, _dir, _) = conformance::session_with_layer();
        let before = s.project_json().unwrap();
        let jobs = s.jobs().list();
        let control = s.begin_agent_run(&s.document_id().to_string()).unwrap();
        let request =
            InvokeRequest::new("export.extent.check", json!({"extent_mode":"all_layers"}));
        let PreparedInvocation::Extent(invocation) =
            s.prepare_agent_invocation(&control, request.clone())
        else {
            panic!("off-lock extent capture")
        };
        control.stop();
        assert!(
            matches!(invocation.prepare(),Err(value) if matches!(value.outcome(),Outcome::Cancelled {job_id:None}))
        );
        assert_eq!(s.project_json().unwrap(), before);
        assert_eq!(s.jobs().list(), jobs);
        let control = s.begin_agent_run(&s.document_id().to_string()).unwrap();
        let PreparedInvocation::Extent(invocation) = s.prepare_agent_invocation(&control, request)
        else {
            panic!("fresh extent capture")
        };
        let prepared = invocation
            .prepare()
            .unwrap_or_else(|value| panic!("{}", value.to_json()));
        s.set_view_extent(crate::Bbox::new(-1., -1., 2., 2.))
            .unwrap();
        assert!(matches!(
            s.finish_extent_invocation(prepared).outcome(),
            Outcome::StaleRevision { .. }
        ));
        assert_eq!(s.jobs().list(), jobs);
    }
    fn prepare(
        s: &mut Session,
        control: &AgentRunControl,
        path: &std::path::Path,
        key: &str,
    ) -> OutputInvocation {
        let mut request = InvokeRequest::new(
            "export.raster.run",
            json!({"path":path,"format":"png","width":64,"height":768,"world_file":true}),
        )
        .with_idempotency_key(Some(key.into()));
        let prepared = s.prepare_agent_invocation(control, request.clone());
        if let PreparedInvocation::Complete(value) = prepared {
            let diagnostic = value.to_json();
            let Outcome::NeedsApproval { approval_id, .. } = value.into_outcome() else {
                panic!("expected actual file authorization: {diagnostic}")
            };
            s.grant_agent_approval(control, &approval_id).unwrap();
            request.approval_id = Some(approval_id);
            let PreparedInvocation::Output(value) = s.prepare_agent_invocation(control, request)
            else {
                panic!("approved output capture")
            };
            *value
        } else {
            panic!("output must require approval")
        }
    }
    #[test]
    fn output_stop_at_capture_prepare_and_before_publication_preserves_old_files() {
        for boundary in 0..3 {
            let (mut s, dir, _) = conformance::session_with_layer();
            let path = dir.path().join("map.png");
            for name in ["map.png", "map.pgw", "map.prj"] {
                std::fs::write(dir.path().join(name), name).unwrap();
            }
            let before = s.project_json().unwrap();
            let control = s.begin_agent_run(&s.document_id().to_string()).unwrap();
            let invocation = prepare(&mut s, &control, &path, &format!("stop-{boundary}"));
            let outcome = if boundary == 0 {
                control.stop();
                invocation.prepare().err().unwrap()
            } else {
                let prepared = invocation
                    .prepare()
                    .unwrap_or_else(|e| panic!("{}", e.to_json()));
                if boundary == 1 {
                    control.stop();
                    s.finish_output_preparation(prepared).err().unwrap()
                } else {
                    let OutputAdvance::Ready(worker) = s
                        .finish_output_preparation(prepared)
                        .unwrap_or_else(|e| panic!("{}", e.to_json()))
                    else {
                        panic!()
                    };
                    control.stop();
                    worker.run()
                }
            };
            assert!(
                matches!(outcome.outcome(), Outcome::Cancelled { .. }),
                "{}",
                outcome.to_json()
            );
            for name in ["map.png", "map.pgw", "map.prj"] {
                assert_eq!(
                    std::fs::read(dir.path().join(name)).unwrap(),
                    name.as_bytes()
                );
            }
            assert_eq!(s.project_json().unwrap(), before);
            let record = s
                .existing_job(&JobRequest {
                    idempotency_key: Some(format!("stop-{boundary}")),
                    label: None,
                })
                .unwrap();
            assert_eq!(
                record.state,
                JobState::Cancelled,
                "physical completion agrees with Stop"
            );
            assert!(record.outputs.is_empty());
        }
    }
    struct StopOnRows(AgentRunControl);
    impl crate::JobObserver for StopOnRows {
        fn job_event(&self, event: &crate::JobEvent) {
            if event
                .job
                .progress
                .as_ref()
                .is_some_and(|p| p.done > 0 && ["rows", "strips"].contains(&p.stage.as_str()))
            {
                self.0.stop();
            }
        }
    }
    #[test]
    fn output_actual_strip_progress_stop_settles_once_and_retry_never_writes() {
        let (mut s, dir, _) = conformance::session_with_layer();
        let path = dir.path().join("map.png");
        std::fs::write(&path, b"old").unwrap();
        let control = s.begin_agent_run(&s.document_id().to_string()).unwrap();
        s.set_job_observer(Some(std::sync::Arc::new(StopOnRows(control.clone()))));
        let invocation = prepare(&mut s, &control, &path, "row-stop");
        let prepared = invocation
            .prepare()
            .unwrap_or_else(|e| panic!("{}", e.to_json()));
        let OutputAdvance::Ready(worker) = s
            .finish_output_preparation(prepared)
            .unwrap_or_else(|e| panic!("{}", e.to_json()))
        else {
            panic!()
        };
        let outcome = worker.run();
        assert!(
            matches!(outcome.outcome(), Outcome::Cancelled { .. }),
            "{}",
            outcome.to_json()
        );
        assert_eq!(std::fs::read(&path).unwrap(), b"old");
        let record = s
            .existing_job(&JobRequest {
                idempotency_key: Some("row-stop".into()),
                label: None,
            })
            .unwrap();
        assert_eq!(record.state, JobState::Cancelled);
        assert!(record.progress.as_ref().unwrap().done > 0);
        let replay = conformance::invoke_approved(
            &mut s,
            InvokeRequest::new(
                "export.raster.run",
                json!({"path":path,"format":"png","width":64,"height":768,"world_file":true}),
            )
            .with_idempotency_key(Some("row-stop".into())),
        );
        let Outcome::Success { result, .. } = replay else {
            panic!("{}", replay.to_json())
        };
        assert_eq!(result["id"], json!(record.id));
        assert_eq!(std::fs::read(path).unwrap(), b"old");
    }
    struct CancellingEvent(std::sync::Mutex<std::sync::mpsc::Sender<()>>);
    impl crate::JobObserver for CancellingEvent {
        fn job_event(&self, event: &crate::JobEvent) {
            if event.job.state == JobState::Cancelling {
                let _ = self.0.lock().unwrap().send(());
            }
        }
    }
    #[test]
    fn output_stop_during_tile_cache_preparation_retains_owner_and_starts_no_later_fetch() {
        use carto_data::tiles::{TileCoord, test_tiles};
        use carto_testkit::tiles::TileServer;
        use std::sync::{
            Arc, Mutex,
            atomic::{AtomicBool, Ordering},
            mpsc,
        };
        let (reached_tx, reached_rx) = mpsc::channel();
        let (resume_tx, resume_rx) = mpsc::channel();
        let first = Arc::new(AtomicBool::new(true));
        let resume = Mutex::new(resume_rx);
        let server = TileServer::start(move |_| {
            if first.swap(false, Ordering::AcqRel) {
                reached_tx.send(()).unwrap();
                resume
                    .lock()
                    .unwrap()
                    .recv_timeout(std::time::Duration::from_secs(10))
                    .expect("release actual pending tile request");
            }
            Some(("application/x-protobuf", test_tiles::mvt()))
        });
        let mut s = Session::new("Stopped tile output");
        s.set_view_extent(TileCoord::new(0, 0, 0).unwrap().bounds())
            .unwrap();
        for name in ["first", "second"] {
            s.add_vector_tile_layer(crate::VectorTileSpec {
                name: name.into(),
                url: carto_core::TileUrl::Xyz(
                    server.url(&format!("/{name}/{{z}}/{{x}}/{{y}}.pbf")),
                ),
                source_layer: "water".into(),
                min_zoom: 1,
                max_zoom: 1,
                attribution: None,
            })
            .unwrap();
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("retained.png");
        std::fs::write(&path, b"prior output").unwrap();
        let before = s.project_json().unwrap();
        let control = s.begin_agent_run(&s.document_id().to_string()).unwrap();
        let mut request = InvokeRequest::new(
            "export.raster_remote.run",
            json!({"path":path,"format":"png","width":64,"height":64}),
        );
        let PreparedInvocation::Complete(staged) =
            s.prepare_agent_invocation(&control, request.clone())
        else {
            panic!("explicit approval")
        };
        let Outcome::NeedsApproval { approval_id, .. } = staged.into_outcome() else {
            panic!("network and destination approval")
        };
        s.grant_agent_approval(&control, &approval_id).unwrap();
        request.approval_id = Some(approval_id);
        let PreparedInvocation::Output(invocation) = s.prepare_agent_invocation(&control, request)
        else {
            panic!("owned output capture")
        };
        let id = invocation.target.job_id.clone();
        let (cancel_tx, cancel_rx) = mpsc::channel();
        s.set_job_observer(Some(Arc::new(CancellingEvent(Mutex::new(cancel_tx)))));
        let worker = std::thread::spawn(move || invocation.prepare());
        reached_rx
            .recv_timeout(std::time::Duration::from_secs(10))
            .expect("actual first tile request reached fixture");
        control.stop();
        cancel_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("acknowledged cancellation retains physical request");
        assert_eq!(s.job_record(&id).unwrap().state, JobState::Cancelling);
        assert!(
            s.jobs()
                .retirement_snapshot()
                .physical_live_job_ids
                .contains(&id)
        );
        assert_eq!(server.requests().len(), 1);
        resume_tx.send(()).unwrap();
        let outcome = worker
            .join()
            .unwrap()
            .err()
            .expect("stopped tile preparation cannot publish");
        assert!(
            matches!(outcome.outcome(), Outcome::Cancelled { .. }),
            "{}",
            outcome.to_json()
        );
        assert_eq!(
            server.requests().len(),
            1,
            "no later tile/layer fetch starts after Stop"
        );
        assert_eq!(s.job_record(&id).unwrap().state, JobState::Cancelled);
        assert!(
            !s.jobs()
                .retirement_snapshot()
                .physical_live_job_ids
                .contains(&id)
        );
        assert_eq!(std::fs::read(path).unwrap(), b"prior output");
        assert_eq!(s.project_json().unwrap(), before);
    }
    #[test]
    fn output_stop_during_real_network_preparation_retains_physical_owner_until_return() {
        use carto_testkit::terrain::http::{HttpResource, ResponseGate, TerrainHttpServer};
        let (mut s, dir, _) = conformance::session_with_layer();
        let source = dir.path().join("source.tif");
        s.prepare_raster_export(&crate::RasterExportOptions {
            format: crate::RasterFormat::Tiff {
                compression: crate::TiffCompression::None,
            },
            size: crate::ExportSize::Pixels {
                width: 48,
                height: 32,
                dpi: 72.,
            },
            ..Default::default()
        })
        .unwrap()
        .run(&source, &mut |_| true)
        .unwrap();
        let raster = s.import_raster(&source, None).unwrap().id.parse().unwrap();
        let server = TerrainHttpServer::start();
        let gate = ResponseGate::default();
        let mut resource = HttpResource::new(
            std::fs::read(source).unwrap(),
            "\"gated-output\"",
            "image/tiff",
        );
        resource.before_headers = Some(gate.clone());
        server.set("/source.tif", resource);
        let carto_core::LayerKind::Raster { source, .. } =
            &mut s.project.layer_mut(raster).unwrap().kind
        else {
            panic!()
        };
        *source = carto_core::RasterSource::File {
            path: format!("/vsicurl/{}", server.url("/source.tif")).into(),
            managed: None,
        };
        let path = dir.path().join("old.png");
        std::fs::write(&path, b"old").unwrap();
        let control = s.begin_agent_run(&s.document_id().to_string()).unwrap();
        let mut request = InvokeRequest::new(
            "export.raster_remote.run",
            json!({"path":path,"format":"png","width":48,"height":32}),
        )
        .with_idempotency_key(Some("network-stop".into()));
        let PreparedInvocation::Complete(staged) =
            s.prepare_agent_invocation(&control, request.clone())
        else {
            panic!()
        };
        let Outcome::NeedsApproval { approval_id, .. } = staged.into_outcome() else {
            panic!()
        };
        s.grant_agent_approval(&control, &approval_id).unwrap();
        request.approval_id = Some(approval_id);
        let PreparedInvocation::Output(invocation) = s.prepare_agent_invocation(&control, request)
        else {
            panic!()
        };
        let job_id = invocation.target.job_id.clone();
        let registry = s.jobs();
        let (sent, received) = std::sync::mpsc::channel();
        s.set_job_observer(Some(std::sync::Arc::new(CancellingEvent(
            std::sync::Mutex::new(sent),
        ))));
        let worker = std::thread::spawn(move || invocation.prepare());
        let reached = server.wait_for_requests(1, std::time::Duration::from_secs(10));
        if !reached {
            gate.release();
            let _ = worker.join();
            panic!("actual GDAL request reached fixture");
        }
        control.stop();
        let acknowledged = received.recv_timeout(std::time::Duration::from_secs(3));
        let during = registry.record(&job_id).unwrap();
        gate.release();
        let result = worker.join().unwrap();
        assert!(
            acknowledged.is_ok(),
            "Stop reached the shared controller without a Session lock"
        );
        assert_eq!(during.state, JobState::Cancelling);
        let outcome = result
            .err()
            .expect("stopped preparation returns no prepared worker");
        assert!(
            matches!(outcome.outcome(), Outcome::Cancelled { .. }),
            "{}",
            outcome.to_json()
        );
        assert_eq!(registry.record(&job_id).unwrap().state, JobState::Cancelled);
        assert_eq!(std::fs::read(path).unwrap(), b"old");
    }
    struct StopAfterPublish(AgentRunControl);
    impl crate::JobObserver for StopAfterPublish {
        fn job_event(&self, event: &crate::JobEvent) {
            if event.job.state == JobState::Completed
                && event.job.outputs.iter().any(|o| o.published)
            {
                self.0.stop();
            }
        }
    }
    #[test]
    fn output_stop_after_issue_reports_actual_published_files() {
        let (mut s, dir, _) = conformance::session_with_layer();
        let path = dir.path().join("map.png");
        std::fs::write(&path, b"old").unwrap();
        let control = s.begin_agent_run(&s.document_id().to_string()).unwrap();
        s.set_job_observer(Some(std::sync::Arc::new(StopAfterPublish(control.clone()))));
        let invocation = prepare(&mut s, &control, &path, "after-issue");
        let prepared = invocation
            .prepare()
            .unwrap_or_else(|e| panic!("{}", e.to_json()));
        let OutputAdvance::Ready(worker) = s
            .finish_output_preparation(prepared)
            .unwrap_or_else(|e| panic!("{}", e.to_json()))
        else {
            panic!()
        };
        let value = worker.run();
        assert!(control.is_stopped());
        let Outcome::Success { result, .. } = value.into_outcome() else {
            panic!("issued output remains factual")
        };
        assert_eq!(result["commit_state"], "committed");
        assert!(path.with_extension("pgw").exists());
        assert_ne!(std::fs::read(&path).unwrap(), b"old");
        assert_eq!(
            s.existing_job(&JobRequest {
                idempotency_key: Some("after-issue".into()),
                label: None
            })
            .unwrap()
            .state,
            JobState::Completed
        );
    }
    #[test]
    fn output_stale_source_and_preview_scope_refuse_before_output() {
        let (mut s, dir, id) = conformance::session_with_layer();
        let path = dir.path().join("map.png");
        let control = s.begin_agent_run(&s.document_id().to_string()).unwrap();
        let invocation = prepare(&mut s, &control, &path, "stale");
        let prepared = invocation
            .prepare()
            .unwrap_or_else(|e| panic!("{}", e.to_json()));
        s.rename_layer(&id, "Manual change").unwrap();
        assert!(
            matches!(s.finish_output_preparation(prepared),Err(value) if matches!(value.outcome(),Outcome::StaleRevision{..}))
        );
        assert!(!path.exists());
        let preview = s
            .begin_agent_run_scoped(
                &s.document_id().to_string(),
                Some(vec!["layer.tree.list".into()]),
                true,
            )
            .unwrap();
        assert!(
            matches!(s.prepare_agent_invocation(&preview,InvokeRequest::new("export.raster.run",json!({"path":path,"format":"png","width":8,"height":8}))),PreparedInvocation::Complete(value) if matches!(value.outcome(),Outcome::Unavailable{state,..} if state=="outside-interactive-preview"))
        );
    }
}
