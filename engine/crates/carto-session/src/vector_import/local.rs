//! Selected file intake. A single snapshot owns every sublayer. Even a
//! failure on the final table leaves the live database and History untouched.
mod kml;
mod parquet;
#[cfg(test)]
mod tests;
use super::*;
use crate::{JobRequest, Started};
use carto_core::{LayerSource, RasterSource, RasterStyle, command::CommitControl};
pub use carto_data::join::sheet::{SheetMapping, SheetReview};
pub use carto_data::local::sheet::TableRead;
pub use carto_data::local::{LocalChoice, LocalFile, LocalReport, LocalSelection};
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Clone, Default)]
pub struct LocalStop {
    pub(crate) token: Arc<AtomicBool>,
    pub(crate) publication: CommitControl,
}

impl LocalStop {
    pub fn cancel(&self) {
        self.publication.stop();
        self.token.store(true, Ordering::Release);
    }
    pub(crate) fn check(&self) -> Result<(), SessionError> {
        if self.token.load(Ordering::Acquire) || self.publication.is_stopped() {
            Err(SessionError::Cancelled)
        } else {
            Ok(())
        }
    }
    pub fn inspect(&self, path: &Path) -> Result<LocalReport, SessionError> {
        self.inspect_with(path, None)
    }
    pub fn worksheet_names(&self, path: &Path) -> Result<Vec<String>, SessionError> {
        let names = LocalFile::worksheet_names(path, &self.token)?;
        self.check()?;
        Ok(names)
    }

    pub fn inspect_with(
        &self,
        path: &Path,
        options: Option<&TableRead>,
    ) -> Result<LocalReport, SessionError> {
        let file = LocalFile::inspect_with(path, options, &self.token)?;
        self.check()?;
        Ok(file.report)
    }
}

pub(super) struct Plan<'a> {
    pub file: &'a LocalFile,
    pub selection: &'a LocalSelection,
    pub stop: &'a Arc<AtomicBool>,
    pub archive: String,
}

impl Plan<'_> {
    pub(super) fn source(
        &self,
        path: &Path,
        choice: &LocalChoice,
    ) -> Result<LayerSource, SessionError> {
        let layer = self.file.layer(choice)?;
        let mut selection =
            serde_json::to_value(choice).map_err(|e| SessionError::Other(e.to_string()))?;
        if let Some(origin) = self.file.gpx_provenance(&self.archive) {
            selection["gpx"] = origin;
        } else if let Some((column, metadata)) = self.file.parquet_source(choice.index) {
            selection = serde_json::json!({"choice":choice,"column":column,"metadata":metadata,"crs":layer.crs});
        }
        Ok(LayerSource::LocalFileV1 {
            file: path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
            sublayer: layer.name.clone(),
            driver: layer.driver.clone(),
            sha256: self.selection.digest.clone(),
            selection,
        })
    }
}

pub struct LocalCapture {
    basis: VectorImportSnapshot,
    incarnation: String,
    revision: u64,
    selection: LocalSelection,
}

enum Pending {
    Vector(Box<PreparedVectorImport>),
    Raster(Box<Layer>, Option<View>),
}

pub struct LocalPrepared {
    outcome: Pending,
    incarnation: String,
    revision: u64,
    stop: LocalStop,
}

impl LocalCapture {
    pub fn prepare(self, stop: LocalStop) -> Result<LocalPrepared, SessionError> {
        stop.check()?;
        let path = &self.basis.source;
        let options = self.selection.layers.first().and_then(|c| c.sheet.as_ref());
        let file = LocalFile::inspect_with(path, options, &stop.token)?;
        file.verify(&self.selection)?;
        let plan = Plan {
            file: &file,
            selection: &self.selection,
            stop: &stop.token,
            archive: format!("__carto_gpx_{}", uuid::Uuid::new_v4().simple()),
        };
        let outcome = if let Some(info) = file.raster() {
            let choice = &self.selection.layers[0];
            let mut layer = Layer::raster(
                file.layer(choice)?.name.clone(),
                RasterSource::File {
                    path: path.clone(),
                    managed: None,
                },
                RasterStyle::default_for(info.bands, info.alpha_band),
            );
            layer.source = Some(plan.source(path, choice)?);
            let fit = info
                .extent_in(&self.basis.crs.to_auth_string())
                .filter(|e| self.basis.empty && e.is_valid())
                .map(|e| e.padded(0.05))
                .filter(Bbox::is_valid)
                .map(|extent| View {
                    extent,
                    ..self.basis.view
                });
            Pending::Raster(Box::new(layer), fit)
        } else {
            Pending::Vector(Box::new(self.basis.prepare_inputs(Some(&plan))?))
        };
        stop.check()?;
        Ok(LocalPrepared {
            outcome,
            incarnation: self.incarnation,
            revision: self.revision,
            stop,
        })
    }
}

impl Session {
    pub fn inspect_local(&self, path: &Path) -> Result<LocalReport, SessionError> {
        self.inspect_sheet(path, None)
    }
    pub fn inspect_sheet(
        &self,
        path: &Path,
        options: Option<&TableRead>,
    ) -> Result<LocalReport, SessionError> {
        let stop = LocalStop::default();
        let _lease = self
            .active_agent_run()
            .map(|agent| agent.track_read_cancellation(&stop.token))
            .transpose()?;
        stop.inspect_with(path, options)
    }

    pub fn capture_local(
        &self,
        path: &Path,
        selection: LocalSelection,
    ) -> Result<LocalCapture, SessionError> {
        if let Some(target) = &selection.refresh {
            self.kml_refresh_target(target)?;
        }
        Ok(LocalCapture {
            basis: self.snapshot_vector_import(path, None)?,
            incarnation: self.agent_document_control().incarnation_id().to_string(),
            revision: self.revision(),
            selection,
        })
    }

    pub fn publish_local(&mut self, prepared: LocalPrepared) -> Result<LayerSummary, SessionError> {
        let LocalPrepared {
            outcome,
            incarnation,
            revision,
            stop,
        } = prepared;
        self.check_page_snapshot(&incarnation, revision)?;
        self.terrain_writable()?;
        if self.history.is_open() {
            return Err(SessionError::Other(
                "Finish the current edit before importing".into(),
            ));
        }
        stop.check()?;
        match outcome {
            Pending::Vector(p) => {
                let label = if p.kml_refresh.is_some() {
                    "Refresh KML"
                } else {
                    "Import Local Data"
                };
                self.commit_vector_import_with_job(*p, label.into(), Some(&stop.publication))
            }
            Pending::Raster(layer, view) => {
                let id = layer.id;
                if self.db.is_none() {
                    self.db = Some(Database::open_local_candidate(None)?)
                }
                self.history.transaction_for_with_job_publication(
                    &mut self.project,
                    "Link GeoTIFF",
                    None,
                    Some(&stop.publication),
                    |h, p| {
                        h.execute(
                            p,
                            Box::new(AddLayer {
                                layer: *layer,
                                index: None,
                            }),
                        )?;
                        if let Some(view) = view {
                            h.execute(p, Box::new(SetView::new(view)))?;
                        }
                        Ok::<_, SessionError>(())
                    },
                    || (),
                )?;
                self.layer_summary(id)
            }
        }
    }

    pub fn import_local_job(
        &mut self,
        path: &Path,
        selection: LocalSelection,
        request: JobRequest,
    ) -> Result<Started<LayerSummary>, SessionError> {
        self.run_inline_import(
            "data.local.import",
            "Import Local Data".into(),
            request,
            |s| {
                let stop = LocalStop::default();
                let _lease = s
                    .active_agent_run()
                    .map(|agent| agent.track_read_cancellation(&stop.token))
                    .transpose()?;
                let prepared = s.capture_local(path, selection)?.prepare(stop)?;
                s.publish_local(prepared)
            },
            |layer| layer.id.clone(),
        )
    }
}
