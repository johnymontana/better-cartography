use super::super::{PreparedSceneSurface, SceneSurfaceSnapshot, SceneWindow, SurfaceTask};
use super::{LabelContext, TerrainLabelReport, capture_label_context, review_labels, solve_labels};
use crate::{
    AgentDocumentControl, AgentRunControl, DataVersion, JobHandle, JobId, JobKind, JobRequest,
    JobSpec, JobTicket, Session, SessionError, Started, page_terrain::raster_size,
    terrain_assets::PreparedTerrainSources, terrain_source::problem,
};
use carto_core::scene_view::ScenePose;
use carto_terrain::TerrainReadControl;

/// A missing scene/view still has its own editable lettering. Retain that
/// review path without substituting any other view or reading unrelated data.
enum Source<T> {
    Grid(Box<T>),
    Unlinked(Box<JobHandle>),
}

struct Scope {
    owner: AgentDocumentControl,
    agent: Option<AgentRunControl>,
    data: Option<DataVersion>,
    control: TerrainReadControl,
}

pub struct SceneLabelsSnapshot {
    source: Source<(SceneSurfaceSnapshot, ScenePose)>,
    scope: Scope,
    art_id: String,
    revision: u64,
    size: [f64; 2],
    context: LabelContext,
}

pub struct PreparedSceneLabels {
    source: Source<PreparedSceneSurface>,
    scope: Scope,
    report: TerrainLabelReport,
}

/// The app presents a copy. Authoring always uses this original, checked
/// review and its source stamps, never fields supplied by the UI.
pub struct TerrainLabelRead {
    scope: Scope,
    sources: Option<PreparedTerrainSources>,
    report: TerrainLabelReport,
}

impl TerrainLabelRead {
    pub fn report(&self) -> &TerrainLabelReport {
        &self.report
    }

    pub(super) fn check(&self, s: &Session) -> Result<(), SessionError> {
        s.check_revision(Some(self.report.revision))?;
        self.scope.control.check_cancelled()?;
        if self.scope.owner.is_closed()
            || !self.scope.owner.same_document(&s.agent_document_control())
            || s.mask_version() != self.scope.data
        {
            return Err(problem(
                "/art_id",
                "source_changed",
                "The document or label source changed. Review the frame again.",
            ));
        }
        if let Some(sources) = &self.sources {
            sources
                .sources
                .check_source_revisions(&self.scope.control)?;
        }
        Ok(())
    }
}

impl Session {
    pub(crate) fn snapshot_page_surface(
        &self,
        scene_id: &str,
        window: Option<SceneWindow>,
        expected_revision: u64,
        control: TerrainReadControl,
    ) -> Result<SceneSurfaceSnapshot, SessionError> {
        self.capture_scene_surface(
            scene_id,
            window,
            expected_revision,
            control,
            JobRequest::default(),
            SurfaceTask::Page,
        )?
        .into_new()
    }

    pub fn review_terrain_labels(
        &self,
        art_id: &str,
        expected_revision: u64,
        control: TerrainReadControl,
    ) -> Result<TerrainLabelReport, SessionError> {
        let snapshot = self.snapshot_scene_labels(art_id, expected_revision, control)?;
        Ok(self.finish_scene_labels(snapshot.prepare()?)?.report)
    }

    pub(crate) fn review_terrain_labels_job(
        &self,
        art_id: &str,
        expected_revision: u64,
        request: JobRequest,
    ) -> Result<Started<(JobId, TerrainLabelReport)>, SessionError> {
        let snapshot = match self.capture_labels(
            art_id,
            expected_revision,
            TerrainReadControl::new(256 * 1024 * 1024)?,
            request,
        )? {
            Started::Existing(record) => return Ok(Started::Existing(record)),
            Started::New(snapshot) => snapshot,
        };
        let job = match &snapshot.source {
            Source::Grid(surface) => surface.0.job_id(),
            Source::Unlinked(job) => job.id(),
        }
        .clone();
        Ok(Started::New((
            job,
            self.finish_scene_labels(snapshot.prepare()?)?.report,
        )))
    }

    pub fn snapshot_scene_labels(
        &self,
        art_id: &str,
        expected_revision: u64,
        control: TerrainReadControl,
    ) -> Result<SceneLabelsSnapshot, SessionError> {
        self.capture_labels(art_id, expected_revision, control, JobRequest::default())?
            .into_new()
    }

    fn capture_labels(
        &self,
        art_id: &str,
        expected_revision: u64,
        control: TerrainReadControl,
        request: JobRequest,
    ) -> Result<Started<SceneLabelsSnapshot>, SessionError> {
        self.check_revision(Some(expected_revision))?;
        control.check_cancelled()?;
        let frame = self.terrain_frame(art_id)?;
        let context = capture_label_context(&self.project, self.existing_art(art_id)?)?;
        let source = if let Some(pose) = frame.pose {
            self.capture_scene_surface(
                &frame.scene_id,
                None,
                expected_revision,
                control.clone(),
                request,
                SurfaceTask::Labels,
            )?
            .map(|s| Source::Grid(Box::new((s, pose))))
        } else {
            let stop = control.clone();
            let mut spec = JobSpec::import("art.terrain_frame.check_labels", request)
                .labelled("Review unlinked terrain lettering")
                .run_inline()
                .on_cancel(move || stop.cancel());
            spec.kind = JobKind::Terrain;
            match self.register_job_with_read_cancellation(spec, control.cancellation_token())? {
                JobTicket::New(job) => Started::New(Source::Unlinked(Box::new(job))),
                JobTicket::Existing(record) => Started::Existing(record),
            }
        };
        Ok(source.map(|source| SceneLabelsSnapshot {
            source,
            art_id: frame.art_id,
            revision: expected_revision,
            size: [frame.width, frame.height],
            context,
            scope: Scope {
                owner: self.agent_document_control(),
                agent: self.active_agent_run(),
                data: self.mask_version(),
                control,
            },
        }))
    }

    pub fn finish_scene_labels(
        &self,
        prepared: PreparedSceneLabels,
    ) -> Result<TerrainLabelRead, SessionError> {
        let PreparedSceneLabels {
            source,
            scope,
            report,
        } = prepared;
        let sources = match source {
            Source::Grid(surface) => {
                if surface.job.cancel_requested() || scope.control.check_cancelled().is_err() {
                    return surface
                        .job
                        .finish(Err(SessionError::Cancelled), Vec::new(), None);
                }
                let sources = surface.sources.clone();
                self.finish_scene_surface(*surface)?;
                Some(sources)
            }
            Source::Unlinked(job) => {
                let checked = self.publish_captured_runtime_state(
                    &scope.owner,
                    scope.agent.as_ref().map(|a| (a, report.revision)),
                    || {
                        scope.control.check_cancelled()?;
                        self.check_revision(Some(report.revision))
                    },
                );
                job.finish(checked, Vec::new(), None)?;
                None
            }
        };
        Ok(TerrainLabelRead {
            scope,
            sources,
            report,
        })
    }
}

impl SceneLabelsSnapshot {
    pub fn prepare(self) -> Result<PreparedSceneLabels, SessionError> {
        let control = &self.scope.control;
        let [width_pt, height_pt] = self.size;
        let (source, labels) = match self.source {
            Source::Grid(input) => {
                let (snapshot, pose) = *input;
                let surface = snapshot.prepare()?;
                let rows = review_labels(
                    &surface.result,
                    pose,
                    raster_size(width_pt, height_pt),
                    self.size,
                    &self.context,
                    control,
                );
                let labels = match rows {
                    Ok(rows) => rows,
                    Err(e) => return surface.job.finish(Err(e), Vec::new(), None),
                };
                (Source::Grid(Box::new(surface)), labels)
            }
            Source::Unlinked(job) => {
                job.start_unless_cancelled(&|| control.check_cancelled().is_err())?;
                let mut labels = self.context.saved();
                for row in &mut labels {
                    row.problem = Some(
                        "Relink this frame to a scene and saved view to review its lettering."
                            .into(),
                    );
                }
                if let Err(e) = solve_labels(&mut labels, &self.context.obstacles, control) {
                    return job.finish(Err(e), Vec::new(), None);
                }
                (Source::Unlinked(job), labels)
            }
        };
        let report = TerrainLabelReport {
            art_id: self.art_id,
            revision: self.revision,
            width_pt,
            height_pt,
            labels,
        };
        Ok(PreparedSceneLabels {
            source,
            scope: self.scope,
            report,
        })
    }
}
