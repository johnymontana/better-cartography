//! Keep terrain-free M1 assets/tiles and scene-unit SVG on the existing writer.
//! Capture is short; SQL/scene construction runs on the captured read connection.
use crate::map_export::{
    ExportCommitState, ExportLayout, ExportPublication, MapExportControl, MapExportFormat,
    MapExportOptions, MapExportResult, MapPreviewSource, SceneMemory,
};
use crate::{RasterExportJob, RasterExportOptions, Session, SessionError, SvgExportJob};
use carto_terrain::TerrainMemoryReservation;
pub(super) struct Capture {
    database: carto_data::DatabaseReadCapture,
    project: carto_core::Project,
    scene: carto_render::SceneOptions,
    options: MapExportOptions,
    svg_size: Option<(u32, u32)>,
    source: MapPreviewSource,
    control: MapExportControl,
    agent: Option<crate::publication::AgentExportBinding>,
    _assets: TerrainMemoryReservation,
}
pub(super) struct Prepared {
    pub source: MapPreviewSource,
    pub job: Job,
}
pub(super) struct Job {
    kind: Kind,
    control: MapExportControl,
    layout: ExportLayout,
    _assets: TerrainMemoryReservation,
    _scene: SceneMemory,
}
enum Kind {
    Raster(Box<RasterExportJob>),
    Svg(Box<SvgExportJob>),
}
impl Capture {
    pub fn new(
        s: &Session,
        options: MapExportOptions,
        svg_size: Option<(u32, u32)>,
        control: &MapExportControl,
        agent: Option<crate::publication::AgentExportBinding>,
    ) -> Result<Self, SessionError> {
        let bytes = s
            .assets
            .iter()
            .try_fold(0u64, |n, (_, a)| n.checked_add(a.bytes.len() as u64))
            .ok_or_else(|| SessionError::Other("export assets overflow".into()))?;
        Ok(Self {
            database: s
                .db
                .as_ref()
                .ok_or(SessionError::NoDatabase)?
                .capture_read_snapshot()?,
            project: s.project.clone(),
            scene: s.export_scene_options(),
            options,
            svg_size,
            source: s.map_output_source(control)?,
            control: control.clone(),
            agent,
            _assets: control.terrain().reserve_bytes(bytes)?,
        })
    }
    pub fn prepare(self) -> Result<Prepared, SessionError> {
        let _lease = self.source.register(self.control.terrain())?;
        let (scene_memory, admission) = SceneMemory::new(self.control.terrain(), true)?;
        let layout = ExportLayout::new(
            self.options.size,
            self.options.extent.unwrap_or(self.project.view.extent),
        )?;
        let viewport = match self.options.format {
            MapExportFormat::Raster {
                format,
                bits,
                background,
                world_file,
            } => {
                crate::raster_export_geometry(
                    &self.project,
                    &RasterExportOptions {
                        format,
                        bits,
                        background,
                        world_file,
                        size: self.options.size,
                        extent: self.options.extent,
                    },
                )?
                .viewport
            }
            MapExportFormat::Svg(options) => {
                let (width, height) = self.svg_size.expect("legacy SVG size");
                carto_render::Viewport::fit(
                    options
                        .extent
                        .or(self.options.extent)
                        .unwrap_or(self.project.view.extent),
                    width,
                    height,
                )
            }
        };
        let mut source_warnings = Vec::new();
        let mut database = self.database.prepare_cancellable_with(
            self.control.terrain(),
            "agent-output-legacy-snapshot-cancel",
            |db| {
                source_warnings = carto_render::scene::prepare_legacy_export_sources(
                    db,
                    &self.project,
                    &viewport,
                    &admission,
                )
                .map_err(|error| carto_data::DataError::Other(error.to_string()))?;
                Ok(())
            },
        )?;
        database.set_export_row_limit(self.control.terrain().clone(), 32 << 20);
        let mut kind = match self.options.format {
            MapExportFormat::Raster {
                format,
                bits,
                background,
                world_file,
            } => {
                let options = RasterExportOptions {
                    format,
                    bits,
                    background,
                    world_file,
                    size: self.options.size,
                    extent: self.options.extent,
                };
                let mut job = crate::raster_job_with_admission(
                    database.database(),
                    &self.project,
                    &options,
                    self.scene,
                    Some(admission),
                )?;
                job.agent = self.agent;
                Kind::Raster(Box::new(job))
            }
            MapExportFormat::Svg(options) => {
                let (width, height) = self
                    .svg_size
                    .expect("only legacy scene-unit SVG enters this route");
                let viewport = carto_render::Viewport::fit(
                    options
                        .extent
                        .or(self.options.extent)
                        .unwrap_or(self.project.view.extent),
                    width,
                    height,
                );
                let dl = carto_render::scene::build_legacy_export_scene(
                    database.database(),
                    &self.project,
                    &viewport,
                    self.scene,
                    admission,
                )?;
                Kind::Svg(Box::new(SvgExportJob {
                    agent: self.agent,
                    dl,
                    width,
                    height,
                    options: crate::SvgExportOptions {
                        extent: self.options.extent,
                        ..options
                    },
                }))
            }
        };
        let warnings = match &mut kind {
            Kind::Raster(job) => &mut job.dl.warnings,
            Kind::Svg(job) => &mut job.dl.warnings,
        };
        for warning in source_warnings {
            if !warnings.contains(&warning) {
                warnings.push(warning);
            }
        }
        database.validate()?;
        self.control.terrain().check_cancelled()?;
        Ok(Prepared {
            source: self.source,
            job: Job {
                kind,
                control: self.control,
                layout,
                _assets: self._assets,
                _scene: scene_memory,
            },
        })
    }
}
impl Job {
    pub fn run(self, path: &std::path::Path, handle: crate::JobHandle) -> MapExportResult {
        let warnings = match &self.kind {
            Kind::Raster(j) => j.dl.warnings.clone(),
            Kind::Svg(j) => j.dl.warnings.clone(),
        };
        let (error, publication) = match &self.kind {
            Kind::Raster(j) => {
                let (r, p) = j.run_staged(
                    path,
                    &mut |_| self.control.terrain().check_cancelled().is_ok(),
                    Some(&handle),
                    &|| self.control.terrain().check_cancelled().is_err(),
                );
                (r.err(), p)
            }
            Kind::Svg(j) => {
                let (r, p) = j.run_staged_admitted(
                    path,
                    &mut |_| self.control.terrain().check_cancelled().is_ok(),
                    Some(&handle),
                    Some(self.control.terrain()),
                );
                (r.err(), p)
            }
        };
        let cancelled = matches!(error, Some(SessionError::Cancelled))
            || self.control.terrain().check_cancelled().is_err();
        let publication = publication.unwrap_or_else(|| ExportPublication {
            state: ExportCommitState::Uncommitted,
            files: Vec::new(),
            diagnostic: error.map(|e| e.to_string()),
            recovery_directory: None,
            _leases: Vec::new(),
        });
        let result = MapExportResult {
            publication,
            layout: self.layout,
            warnings,
            terrain_color_bits: 8,
            cancelled,
        };
        let mut value = crate::capabilities::output_layout_value(&result.layout);
        value["files"] = serde_json::json!(result.publication.files);
        value["commit_state"] = serde_json::json!(result.publication.state);
        // Legacy M1 writers do not expose phase timings; null is factual.
        value["timings"] = serde_json::Value::Null;
        crate::map_export::record_outcome_with_result(handle, &result, Some(value));
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ExportSize, JobRequest, JobSpec, JobState, JobTicket};

    #[test]
    fn output_tiny_legacy_files_use_bounded_live_ir_without_claiming_the_full_scene_allowance() {
        let (session, dir, _) = crate::capabilities::conformance::session_with_layer();
        let before = session.project_json().unwrap();
        for svg in [false, true] {
            let budget = carto_terrain::TerrainMemoryBudget::new(16 << 20, u64::MAX).unwrap();
            let control = MapExportControl::from_terrain(budget.control());
            let mut options = MapExportOptions::from(crate::RasterExportOptions {
                size: ExportSize::Pixels {
                    width: 32,
                    height: 32,
                    dpi: 72.,
                },
                ..Default::default()
            });
            if svg {
                options.format = MapExportFormat::Svg(Default::default());
            }
            let Prepared { source, job } =
                Capture::new(&session, options, svg.then_some((32, 32)), &control, None)
                    .unwrap()
                    .prepare()
                    .unwrap();
            source.check(&session).unwrap();
            drop(source);
            assert!(budget.used_bytes() >= (2 << 20));
            assert!(
                budget.used_bytes() < (8 << 20),
                "only actual admitted IR is retained"
            );
            let path = dir.path().join(if svg { "tiny.svg" } else { "tiny.png" });
            let operation = if svg {
                "export.svg.run"
            } else {
                "export.raster.run"
            };
            let JobTicket::New(handle) = session
                .jobs()
                .register(JobSpec::export_to(operation, &path, JobRequest::default()))
                .unwrap()
            else {
                panic!("fresh actual output job")
            };
            let id = handle.id().clone();
            handle.start().unwrap();
            let result = job.run(&path, handle);
            assert_eq!(
                result.publication.state,
                ExportCommitState::Committed,
                "{:?}",
                result.publication
            );
            assert!(std::fs::metadata(path).unwrap().len() > 0);
            assert_eq!(
                session.job_record(&id.to_string()).unwrap().state,
                JobState::Completed
            );
            drop(result); // Actual publication metadata can retain its own grant.
            assert_eq!(
                budget.used_bytes(),
                0,
                "completed output releases actual IR and XML owners"
            );
            assert_eq!(session.project_json().unwrap(), before);
        }
    }
}
