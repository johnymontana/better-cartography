//! External geographic delivery, separate from rendered artwork. Preparation
//! never writes the destination. The single irreversible step uses the same
//! pinned publication and job journal as other file exports.
use crate::{JobRequest, JobSpec, Session, SessionError, Started, publication::PublicationStage};
use carto_core::{LayerKind, VectorSource};
use carto_data::{
    DatabaseReadCapture,
    delivery::{DataExportReport, DataExportRequest, ExportSource, PreparedData},
};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

fn invalid(s: impl ToString) -> SessionError {
    SessionError::Other(s.to_string())
}

pub struct DataExportCapture {
    incarnation: String,
    revision: u64,
    data_revision: u64,
    sources: Vec<ExportSource>,
    request: DataExportRequest,
    database: DatabaseReadCapture,
}
pub struct ReviewedExport {
    incarnation: String,
    prepared: PreparedData,
}
pub struct StagedDataExport {
    review: ReviewedExport,
    stage: PublicationStage,
}

impl DataExportCapture {
    pub fn prepare(self, stop: Arc<AtomicBool>) -> Result<ReviewedExport, SessionError> {
        let result = self.request.prepare(
            self.database,
            &self.sources,
            self.revision,
            self.data_revision,
            stop.clone(),
        );
        if stop.load(Ordering::Acquire) {
            return Err(SessionError::Cancelled);
        }
        Ok(ReviewedExport {
            incarnation: self.incarnation,
            prepared: result?,
        })
    }
}

fn validate_destination(path: &Path, extension: &str) -> Result<PathBuf, SessionError> {
    if !path.is_absolute()
        || !path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case(extension))
    {
        return Err(invalid(format!(
            "Choose an absolute output path ending in .{extension}"
        )));
    }
    let parent = path
        .parent()
        .ok_or_else(|| invalid("Missing output directory"))?
        .canonicalize()
        .map_err(invalid)?;
    if parent.ancestors().any(|p| {
        p.extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case(carto_core::package::EXTENSION))
    }) {
        return Err(invalid("Export data outside document packages"));
    }
    match std::fs::symlink_metadata(path) {
        Ok(info) if !info.is_file() => {
            return Err(invalid(
                "Choose a regular file. Links and directories cannot be replaced.",
            ));
        }
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(invalid(e)),
        _ => {}
    }
    if extension == "gpkg" {
        for suffix in ["-wal", "-shm", "-journal"] {
            let mut name = path.as_os_str().to_owned();
            name.push(suffix);
            match std::fs::symlink_metadata(name) {
                Ok(_) => {
                    return Err(invalid(
                        "Close the destination GeoPackage and checkpoint it before replacing it",
                    ));
                }
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(invalid(e)),
                _ => {}
            }
        }
    }
    Ok(parent)
}

impl ReviewedExport {
    pub fn report(&self) -> &DataExportReport {
        self.prepared.report()
    }
    pub fn stage(
        self,
        review: &str,
        path: &Path,
        replace: bool,
    ) -> Result<StagedDataExport, SessionError> {
        if self.prepared.is_cancelled() {
            return Err(SessionError::Cancelled);
        }
        if review != self.report().review {
            return Err(invalid(
                "The data or export options changed. Review the export again.",
            ));
        }
        validate_destination(path, self.report().format.extension())?;
        let stage = if replace {
            PublicationStage::new(path)?
        } else {
            PublicationStage::new_absent(path)?
        };
        let result = self.prepared.write_candidate(stage.candidate());
        if self.prepared.is_cancelled() {
            return Err(SessionError::Cancelled);
        }
        result?;
        validate_destination(stage.candidate(), self.report().format.extension())?;
        Ok(StagedDataExport {
            review: self,
            stage,
        })
    }
}

impl StagedDataExport {
    fn admit(self, s: &Session) -> Result<(PublicationStage, DataExportReport), SessionError> {
        let report = self.review.report();
        let parent = validate_destination(self.stage.destination(), report.format.extension())?;
        if s.package_dir()
            .and_then(|p| p.canonicalize().ok())
            .is_some_and(|p| parent.starts_with(p))
        {
            return Err(invalid("Export outside the current document"));
        }
        s.check_page_snapshot(&self.review.incarnation, report.revision)?;
        if s.data_revision != report.data_revision {
            return Err(invalid(
                "The source tables changed. Review the export again.",
            ));
        }
        if self.review.prepared.is_cancelled() {
            return Err(SessionError::Cancelled);
        }
        Ok((self.stage, self.review.prepared.into_report()))
    }
}

impl Session {
    pub fn capture_data_export(
        &self,
        request: DataExportRequest,
    ) -> Result<DataExportCapture, SessionError> {
        if request.layers.len() > 16 {
            return Err(invalid("Choose up to 16 layers"));
        }
        let mut sources = vec![];
        for choice in &request.layers {
            let id = choice
                .layer_id
                .parse()
                .map_err(|_| invalid("Invalid layer ID"))?;
            let layer = self
                .project
                .layer(id)
                .ok_or_else(|| SessionError::LayerNotFound(choice.layer_id.clone()))?;
            let LayerKind::Vector {
                source:
                    VectorSource::Table {
                        table,
                        geometry_column,
                        crs,
                        derived,
                    },
                ..
            } = &layer.kind
            else {
                return Err(invalid(
                    "Select local table-backed vector or attribute layers",
                ));
            };
            self.require_layer_use(layer, crate::catalog_rights::CatalogUse::Redistribution)?;
            sources.push(ExportSource {
                table: table.clone(),
                geometry: geometry_column.clone(),
                crs: crs.to_auth_string(),
                derived: derived.is_some() || layer.derived_result.is_some(),
            });
        }
        Ok(DataExportCapture {
            incarnation: self.agent_document_control().incarnation_id().to_string(),
            revision: self.revision(),
            data_revision: self.data_revision,
            sources,
            request,
            database: self
                .database()
                .ok_or(SessionError::NoDatabase)?
                .capture_read_snapshot()?,
        })
    }

    fn prepare_data_export(
        &self,
        request: DataExportRequest,
    ) -> Result<ReviewedExport, SessionError> {
        let stop = Arc::default();
        let _lease = self
            .active_agent_run()
            .map(|agent| agent.track_read_cancellation(&stop))
            .transpose()?;
        self.capture_data_export(request)?.prepare(stop)
    }

    pub fn describe_data_export(
        &self,
        request: DataExportRequest,
    ) -> Result<DataExportReport, SessionError> {
        Ok(self.prepare_data_export(request)?.prepared.into_report())
    }

    fn deliver_data(
        &mut self,
        path: &Path,
        job: JobRequest,
        stage: impl FnOnce(&Self) -> Result<StagedDataExport, SessionError>,
    ) -> Result<Started<DataExportReport>, SessionError> {
        self.run_inline_staged(
            JobSpec::export_to("data.vector.export", path, job),
            |s| stage(s)?.admit(s),
            |report| serde_json::json!(report),
            |_, _| {},
        )
    }

    pub fn publish_data_export(
        &mut self,
        staged: StagedDataExport,
    ) -> Result<DataExportReport, SessionError> {
        let path = staged.stage.destination().to_path_buf();
        match self.deliver_data(&path, JobRequest::default(), |_| Ok(staged))? {
            Started::New(report) => Ok(report),
            Started::Existing(_) => Err(invalid("Data export already registered")),
        }
    }

    pub fn export_data_job(
        &mut self,
        request: DataExportRequest,
        review: &str,
        path: &Path,
        replace: bool,
        job: JobRequest,
    ) -> Result<Started<DataExportReport>, SessionError> {
        self.deliver_data(path, job, |s| {
            let stop = Arc::default();
            let _lease = s
                .active_agent_run()
                .map(|agent| agent.track_read_cancellation(&stop))
                .transpose()?;
            s.capture_data_export(request)?
                .prepare(stop)?
                .stage(review, path, replace)
        })
    }
}
#[cfg(test)]
mod tests;
