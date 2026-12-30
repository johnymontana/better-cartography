//! A preview owns a private, verified GeoTIFF. Only adoption is an edit.
//! Re-running always creates a new result, preserving the previous map.
mod publish;
#[cfg(test)]
mod tests;
mod types;
pub(crate) use types::schema_file_contents;
pub use types::*;

use crate::{
    JobHandle, JobRequest, JobSpec, JobTicket, Session, SessionError, TerrainAssetStore,
    terrain_assets::{io, same_file_state},
};
use carto_core::{
    DocumentId, Layer, LayerId, LayerKind, LayerSource, RasterSource,
    raster_preparation::*,
    raster_style::{ClassLegend, class_legend},
    terrain::ManagedTerrainFile,
};
use carto_data::raster_preparation as worker;
use carto_terrain::TerrainReadControl;
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};

fn invalid(error: impl std::fmt::Display) -> SessionError {
    SessionError::Other(error.to_string())
}
fn check(stop: &AtomicBool) -> Result<(), SessionError> {
    if stop.load(Ordering::Acquire) {
        Err(SessionError::Cancelled)
    } else {
        Ok(())
    }
}

pub(crate) fn stamp(path: &Path) -> Result<fs::Metadata, SessionError> {
    let state = fs::symlink_metadata(path).map_err(|e| io(path, e))?;
    if !state.is_file() || state.len() > 8 << 30 {
        return Err(invalid("Use a regular, local GeoTIFF of at most 8 GiB"));
    }
    Ok(state)
}

pub(crate) fn digest(
    path: &Path,
    stop: &AtomicBool,
) -> Result<(String, fs::Metadata), SessionError> {
    let state = stamp(path)?;
    let mut file = fs::File::open(path).map_err(|e| io(path, e))?;
    let mut buffer = vec![0; 64 << 10];
    let mut hash = Sha256::new();
    let mut total = 0;
    loop {
        check(stop)?;
        let count = file.read(&mut buffer).map_err(|e| io(path, e))?;
        if count == 0 {
            break;
        }
        total += count as u64;
        if total > state.len() {
            return Err(invalid("Raster grew while reading"));
        }
        hash.update(&buffer[..count]);
    }
    if total != state.len()
        || !same_file_state(&state, &stamp(path)?)
        || !same_file_state(&state, &file.metadata().map_err(|e| io(path, e))?)
    {
        return Err(invalid("Raster changed while reading"));
    }
    Ok((format!("{:x}", hash.finalize()), state))
}

pub(crate) struct Input {
    pub(crate) path: PathBuf,
    expected: Option<String>,
    class_legend: Option<ClassLegend>,
}
impl Input {
    /// The source owns the meaning of its codes. A caller cannot opt out
    /// of categorical sampling by describing this as a continuous band.
    fn validate_categories(&self, request: &RasterRequest) -> Result<(), SessionError> {
        let Some(legend) = &self.class_legend else {
            return Ok(());
        };
        if !request.categorical || request.bands != [1] {
            return Err(invalid(
                "This class map requires band 1, category codes and nearest sampling.",
            ));
        }
        if legend.classes.iter().any(|(code, _, _)| {
            let value = f64::from(*code);
            value == request.nodata || request.datatype.convert(value) != Some(value)
        }) {
            return Err(invalid(
                "Choose a nodata value outside the legend and an output type that preserves every class code.",
            ));
        }
        Ok(())
    }

    pub(crate) fn identify(
        &self,
        stop: &AtomicBool,
    ) -> Result<(String, fs::Metadata), SessionError> {
        let (hash, state) = digest(&self.path, stop)?;
        if self
            .expected
            .as_ref()
            .is_some_and(|expected| *expected != hash)
        {
            return Err(invalid("Managed GeoTIFF differs from its recorded content"));
        }
        Ok((hash, state))
    }
}

pub struct RasterCapture {
    request: RasterRequest,
    input: Input,
    document_id: DocumentId,
    revision: u64,
    incarnation: String,
    stop: Arc<AtomicBool>,
    progress: Arc<AtomicU64>,
    job: JobHandle,
}

pub struct PreparedRaster {
    report: RasterReport,
    file: ManagedTerrainFile,
    store: TerrainAssetStore,
    incarnation: String,
    source_state: fs::Metadata,
    stop: Arc<AtomicBool>,
}

impl PreparedRaster {
    pub fn report(&self) -> &RasterReport {
        &self.report
    }
}

impl RasterCapture {
    pub fn prepare(self) -> Result<PreparedRaster, SessionError> {
        let Self {
            request,
            input,
            document_id,
            revision,
            incarnation,
            stop,
            progress,
            job,
        } = self;
        let result = (|| {
            job.start_unless_cancelled(&|| stop.load(Ordering::Acquire))?;
            check(&stop)?;
            let read = TerrainReadControl::with_cancellation(64 << 20, stop.clone())?;
            job.progress("Verifying GeoTIFF input", 0, None);
            let (source_sha256, source_state) = input.identify(&stop)?;
            let dir = tempfile::tempdir().map_err(invalid)?;
            let dst = dir.path().join("result.tif");
            let output = worker::prepare(&input.path, &dst, &request, &read, |done, total| {
                progress.store(done * 100 / total, Ordering::Release);
                job.progress("Preparing raster tiles", done, Some(total));
            })?;
            if !same_file_state(&source_state, &stamp(&input.path)?)
                || output.input != worker::inspect(&input.path)?
            {
                return Err(invalid("Source changed during raster preparation"));
            }
            let (output_sha256, state) = digest(&dst, &stop)?;
            if state.len() > MAX_OUTPUT_BYTES {
                return Err(invalid(
                    "The prepared file exceeds the managed raster size limit",
                ));
            }
            let file = ManagedTerrainFile {
                path: format!("assets/rasters/{output_sha256}.tif"),
                sha256: output_sha256.clone(),
                bytes: state.len(),
            };
            let store = TerrainAssetStore::new();
            store.import_file(&dst, Some(&file), &read)?;
            let mut warnings=vec!["Output contains numeric bands. Descriptions, statistics, colour interpretation and other ancillary tags are not copied.".into()];
            if output.input.bands.iter().any(|b| b.alpha) {
                warnings.push(
                    "Alpha is converted to binary validity. Fractional opacity is not retained."
                        .into(),
                );
            }
            if output.rounded_samples > 0 {
                warnings.push(format!(
                    "{} samples rounded. Maximum absolute error {}.",
                    output.rounded_samples, output.max_error
                ));
            }
            let report = RasterReport {
                document_id,
                revision,
                recipe: RasterPreparation {
                    class_legend: input.class_legend,
                    request,
                    input: output.input,
                    source_sha256,
                    output_sha256,
                    operation: output.operation,
                    valid_pixels: output.valid_pixels,
                    rounded_samples: output.rounded_samples,
                },
                output_bytes: file.bytes,
                ranges: output.ranges,
                max_error: output.max_error,
                warnings,
            };
            Ok(PreparedRaster {
                report,
                file,
                store,
                incarnation,
                source_state,
                stop: stop.clone(),
            })
        })();
        job.finish(check(&stop).and(result), vec![], None)
    }
}

impl Session {
    pub(crate) fn preparation_input(&self, id: LayerId) -> Result<Input, SessionError> {
        let layer = self
            .project
            .layer(id)
            .ok_or_else(|| SessionError::LayerNotFound(id.to_string()))?;
        let LayerKind::Raster {
            source: source @ RasterSource::File { managed, .. },
            ..
        } = &layer.kind
        else {
            return Err(invalid("Choose a local GeoTIFF layer"));
        };
        let path = carto_data::xyz::raster_file_path(source, self.raster_package_dir())
            .ok_or_else(|| invalid("The GeoTIFF is unavailable"))?;
        stamp(&path)?;
        let class_legend = class_legend(layer);
        if class_legend.is_none()
            && let Some(LayerSource::Catalog { snapshot }) = &layer.source
            && (snapshot.get("class_legend").is_some_and(|v| !v.is_null())
                || snapshot
                    .get("provider_id")
                    .and_then(serde_json::Value::as_str)
                    == Some("worldcover"))
        {
            return Err(invalid(
                "The source has missing or incompatible class information. Verify the edition before preparing this raster.",
            ));
        }
        Ok(Input {
            path,
            expected: managed.as_ref().map(|f| f.sha256.clone()),
            class_legend,
        })
    }

    pub fn raster_input(&self, id: LayerId) -> Result<RasterSourceFacts, SessionError> {
        Ok(worker::inspect(&self.preparation_input(id)?.path)?)
    }

    pub fn raster_estimate(&self, r: RasterRequest) -> Result<RasterEstimate, SessionError> {
        let source = self.preparation_input(r.source)?;
        source.validate_categories(&r)?;
        let input = worker::inspect(&source.path)?;
        let output_bytes = worker::validate_input(&input, &r)?;
        Ok(RasterEstimate {
            input,
            extent: r.extent(),
            output_bytes,
            temporary_bytes: 2 * output_bytes,
            working_bytes: worker::WORKING_BYTES,
        })
    }

    pub fn capture_raster(
        &self,
        request: RasterRequest,
        stop: Arc<AtomicBool>,
        progress: Arc<AtomicU64>,
    ) -> Result<RasterCapture, SessionError> {
        check(&stop)?;
        request.validate().map_err(invalid)?;
        self.check_unlocked(request.source)?;
        let input = self.preparation_input(request.source)?;
        input.validate_categories(&request)?;
        let cancel = stop.clone();
        let spec = JobSpec::import("data.raster.preview", JobRequest::default())
            .labelled("Prepare raster")
            .for_layer(request.source)
            .run_inline()
            .on_cancel(move || cancel.store(true, Ordering::Release));
        let JobTicket::New(job) = self.register_job_with_read_cancellation(spec, &stop)? else {
            return Err(invalid("Cannot register raster preparation"));
        };
        Ok(RasterCapture {
            request,
            input,
            document_id: self.document_id(),
            revision: self.revision(),
            incarnation: self.agent_document_control().incarnation_id().to_string(),
            stop,
            progress,
            job,
        })
    }
    pub fn raster_preview(
        &self,
        request: RasterRequest,
        stop: Arc<AtomicBool>,
    ) -> Result<RasterReport, SessionError> {
        Ok(self
            .capture_raster(request, stop, Arc::default())?
            .prepare()?
            .report)
    }

    pub fn raster_review(&self) -> RasterReview {
        fn visit(s: &Session, layers: &[Layer], list: &mut RasterReview) {
            for layer in layers {
                if let Some(LayerSource::RasterPreparationV1 { recipe, .. }) = &layer.source {
                    list.0.push((
                        layer.id,
                        (**recipe).clone(),
                        s.preparation_input(recipe.request.source),
                    ));
                }
                if let Some(children) = layer.children() {
                    visit(s, children, list);
                }
            }
        }
        let mut list = RasterReview(vec![]);
        visit(self, &self.project.layers, &mut list);
        list
    }
}

/// Hash on the worker after releasing the native engine lock, once per
/// distinct input. Stale or missing sources never delete a usable result.
pub struct RasterReview(Vec<(LayerId, RasterPreparation, Result<Input, SessionError>)>);
impl RasterReview {
    pub fn inspect(self, stop: &AtomicBool) -> Result<Vec<RasterStatus>, SessionError> {
        let mut history = std::collections::BTreeMap::new();
        let mut results = vec![];
        for (layer, recipe, input) in self.0 {
            check(stop)?;
            let source = history
                .entry(recipe.request.source.to_string())
                .or_insert_with(|| {
                    let input = input?;
                    let facts = worker::inspect(&input.path)?;
                    Ok::<_, SessionError>((input.identify(stop)?.0, facts, input.class_legend))
                });
            check(stop)?;
            let mut warnings = vec![];
            let stale = match source {
                Ok((hash, facts, legend)) => {
                    *hash != recipe.source_sha256
                        || *facts != recipe.input
                        || *legend != recipe.class_legend
                }
                Err(err) => {
                    warnings.push(format!("Cannot verify the source. {err}"));
                    true
                }
            };
            results.push(RasterStatus {
                layer,
                recipe,
                stale,
                warnings,
            });
        }
        Ok(results)
    }
}
