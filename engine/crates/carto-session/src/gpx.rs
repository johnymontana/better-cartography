//! Capture the source under the session lock. All XML construction runs on a
//! clone of the database. Only reviewed, in-memory bytes reach a staged write.
use carto_core::{LayerId, LayerKind, LayerSource, VectorSource};
pub use carto_data::local::gpx::{GpxMapping, GpxReport};
use carto_data::{Database, local::gpx::GpxExport};
use std::{
    fs::File,
    io::Write,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use crate::{
    JobRequest, JobSpec, Session, SessionError, Started, catalog_rights::CatalogUse,
    publication::PublicationStage,
};

fn invalid(s: impl ToString) -> SessionError {
    SessionError::Other(s.to_string())
}

pub struct GpxCapture {
    db: Database,
    export: GpxExport,
    incarnation: String,
    data_revision: u64,
}

pub struct PreparedGpx {
    report: GpxReport,
    xml: Vec<u8>,
    incarnation: String,
    data_revision: u64,
    stop: Arc<AtomicBool>,
}

impl GpxCapture {
    pub fn prepare(self, stop: Arc<AtomicBool>) -> Result<PreparedGpx, SessionError> {
        let result = self.export.generate(&self.db, stop.clone());
        if stop.load(Ordering::Acquire) {
            return Err(SessionError::Cancelled);
        }
        let (report, xml) = result?;
        Ok(PreparedGpx {
            report,
            xml,
            incarnation: self.incarnation,
            data_revision: self.data_revision,
            stop,
        })
    }
}
impl PreparedGpx {
    pub fn report(&self) -> &GpxReport {
        &self.report
    }
    fn check(&self) -> Result<(), SessionError> {
        if self.stop.load(Ordering::Acquire) {
            Err(SessionError::Cancelled)
        } else {
            Ok(())
        }
    }
}

impl Session {
    pub fn capture_gpx(
        &self,
        id: LayerId,
        mapping: GpxMapping,
    ) -> Result<GpxCapture, SessionError> {
        let layer = self
            .project
            .layer(id)
            .ok_or_else(|| SessionError::LayerNotFound(id.to_string()))?;
        let LayerKind::Vector {
            source:
                VectorSource::Table {
                    table,
                    geometry_column,
                    crs,
                    ..
                },
            ..
        } = &layer.kind
        else {
            return Err(invalid("Select a vector table for GPX export"));
        };
        // A GPX file distributes the coordinates even if no fields are mapped.
        self.require_layer_use(layer, CatalogUse::Redistribution)?;
        let extension_count = match &layer.source {
            Some(LayerSource::LocalFileV1 {
                driver, selection, ..
            }) if driver == "GPX" => selection["gpx"]["extensions"]
                .as_u64()
                .ok_or_else(|| invalid("Missing GPX source policy"))?,
            _ => 0,
        };
        let db = self
            .database()
            .ok_or(SessionError::NoDatabase)?
            .try_clone()?;
        Ok(GpxCapture {
            db,
            export: GpxExport {
                layer_id: id,
                revision: self.revision(),
                table: table.clone(),
                geometry: geometry_column.clone(),
                crs: crs.to_auth_string(),
                mapping,
                extension_count,
            },
            incarnation: self.agent_document_control().incarnation_id().to_string(),
            data_revision: self.data_revision,
        })
    }

    pub fn prepare_gpx(
        &self,
        id: LayerId,
        mapping: GpxMapping,
    ) -> Result<PreparedGpx, SessionError> {
        let stop = Arc::default();
        let _lease = self
            .active_agent_run()
            .map(|run| run.track_read_cancellation(&stop))
            .transpose()?;
        self.capture_gpx(id, mapping)?.prepare(stop)
    }

    pub fn publish_gpx(
        &mut self,
        prepared: PreparedGpx,
        review: &str,
        path: &Path,
    ) -> Result<bool, SessionError> {
        prepared.check()?;
        if prepared.report.review != review
            || prepared.data_revision != self.data_revision
            || self
                .check_page_snapshot(&prepared.incarnation, prepared.report.revision)
                .is_err()
        {
            return Err(invalid(
                "The document or GPX choices changed. Review the export again.",
            ));
        }
        // A matching document revision does not guarantee current rights.
        let id = prepared.report.layer_id;
        let layer = self
            .project
            .layer(id)
            .ok_or_else(|| SessionError::LayerNotFound(id.to_string()))?;
        self.require_layer_use(layer, CatalogUse::Redistribution)?;
        if !path.is_absolute()
            || !path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("gpx"))
        {
            return Err(invalid("Choose an absolute path ending in .gpx"));
        }
        let parent = path
            .parent()
            .ok_or_else(|| invalid("Missing output directory"))?
            .canonicalize()
            .map_err(invalid)?;
        if parent.ancestors().any(|p| {
            p.extension()
                .is_some_and(|e| e.eq_ignore_ascii_case(carto_core::package::EXTENSION))
        }) || self
            .package_dir()
            .and_then(|p| p.canonicalize().ok())
            .is_some_and(|p| parent.starts_with(p))
        {
            return Err(invalid("Export GPX outside the document package"));
        }
        if path.try_exists().map_err(invalid)? {
            return Err(invalid(
                "Choose a new GPX filename. Existing files are never overwritten.",
            ));
        }
        let result = self.run_inline_staged(
            JobSpec::export_to("data.gpx.export", path, JobRequest::default()),
            |_| {
                let stage = PublicationStage::new_absent(path)?;
                let mut file = File::create_new(stage.candidate()).map_err(invalid)?;
                file.write_all(&prepared.xml).map_err(invalid)?;
                file.sync_all().map_err(invalid)?;
                prepared.check()?;
                Ok((stage, true))
            },
            |v| serde_json::json!(v),
            |_, _| {},
        )?;
        match result {
            Started::New(v) => Ok(v),
            Started::Existing(_) => Err(invalid("GPX export already registered")),
        }
    }
}

#[cfg(test)]
mod tests;
