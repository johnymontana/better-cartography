//! Deliver the verified analytical file through the existing atomic export path.
use super::*;
use crate::{
    JobRequest, JobSpec,
    map_export::StagedExport,
    publication::{self, AgentExportBinding},
};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Read, Write},
    path::Path,
};

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum RasterDeliveryReceipt {
    Published {
        result_id: ResultId,
        path: PathBuf,
        sha256: String,
        bytes: u64,
    },
    PreviousJob {
        id: String,
        state_name: crate::JobState,
        diagnostic: Option<String>,
    },
}
pub enum BeginRasterDelivery {
    Previous(RasterDeliveryReceipt),
    New(Box<RasterDelivery>),
}
pub struct RasterDelivery {
    id: ResultId,
    file: crate::terrain_assets::ManagedAssetLease,
    input: Option<PathBuf>,
    source_digest: String,
    source_bytes: u64,
    output: PathBuf,
    job: JobHandle,
    read: crate::terrain::TerrainReadLease,
    control: TerrainReadControl,
    owner: Option<AgentExportBinding>,
}
fn check_target(path: &Path, source: Option<&Path>) -> Result<(), SessionError> {
    if !path.is_absolute()
        || !path
            .extension()
            .and_then(|v| v.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("tif") || ext.eq_ignore_ascii_case("tiff"))
    {
        return Err(err(
            "Choose an absolute TIFF filename ending in .tif or .tiff",
        ));
    }
    let parent = fs::canonicalize(
        path.parent()
            .ok_or_else(|| err("Choose a destination folder"))?,
    )
    .map_err(err)?;
    if parent.ancestors().any(|p| {
        p.extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("bcarto"))
    }) {
        return Err(err("Export outside a map package"));
    }
    if source.is_none() && path.try_exists().map_err(err)? {
        return Err(err(
            "The original source layer is unavailable. Export to a new filename to preserve the original.",
        ));
    }
    if let Some(source) = source {
        let destination = fs::canonicalize(path).ok();
        let actual_source = fs::canonicalize(source).ok();
        if path == source || destination.is_some() && destination == actual_source {
            return Err(err("A prepared raster cannot overwrite its source"));
        }
    }
    for suffix in [".aux.xml", ".msk", ".ovr"] {
        let mut sidecar = path.as_os_str().to_owned();
        sidecar.push(suffix);
        if Path::new(&sidecar).try_exists().map_err(err)? {
            return Err(err(format!(
                "An existing {suffix} companion could override the exported samples or georeferencing. Choose another name."
            )));
        }
    }
    Ok(())
}

fn previous(record: JobRecord) -> BeginRasterDelivery {
    BeginRasterDelivery::Previous(RasterDeliveryReceipt::PreviousJob {
        id: record.id.to_string(),
        state_name: record.state,
        diagnostic: record.diagnostic,
    })
}

impl Session {
    pub fn begin_raster_delivery(
        &self,
        id: ResultId,
        expected_revision: u64,
        path: PathBuf,
        request: JobRequest,
        control: TerrainReadControl,
        inline: bool,
    ) -> Result<BeginRasterDelivery, SessionError> {
        if self.revision() != expected_revision {
            return Err(err(
                "The selected result changed; inspect its current revision before export",
            ));
        }
        let r = self
            .project
            .derived_results
            .get(&id)
            .ok_or_else(|| err("The prepared raster was removed"))?;
        let DerivedOperation::PrepareRasterV1 { record } = &r.recipe.parameters else {
            return Err(err("Select a prepared raster result"));
        };
        let DerivedStorage::File { file } = &r.outputs[0].storage else {
            return Err(err("The saved grid has no file"));
        };
        let cancel = control.clone();
        let mut spec = JobSpec::export_to("data.raster.export", &path, request)
            .on_cancel(move || cancel.cancel());
        if let Some(key) = &spec.request.idempotency_key {
            // Include the complete freeze and exact absolute target. Do not claim an
            // old successful external effect for another target, even if it has
            // the same filename or its expected output bytes happen to match.
            spec.request_sha256 = Some(result::signature(&(
                self.document_id(),
                id,
                r.run_id,
                &file.sha256,
                &path,
            ))?);
            if let Some(old) = self.jobs().existing_key(key) {
                spec.verify_replay(&old)?;
                return Ok(previous(old));
            }
        }
        let input = self
            .snapshot_raster_input(RasterInput {
                layer: r.recipe.sources[0].layer_id,
                terrain_source: record.terrain.as_ref().map(|t| t.source_id),
            })
            .ok()
            .map(|s| s.location);
        check_target(&path, input.as_deref())?;
        let file = self
            .terrain_assets
            .require(std::slice::from_ref(file))?
            .pop()
            .ok_or_else(|| err("The stored grid is unavailable"))?;
        let owner = self.agent_export_binding();
        let read = self.terrain_read_guard()?.register(&control)?;
        if inline {
            spec = spec.run_inline();
        }
        let job =
            match self.register_job_with_read_cancellation(spec, control.cancellation_token())? {
                JobTicket::New(handle) => handle,
                JobTicket::Existing(r) => return Ok(previous(r)),
            };
        Ok(BeginRasterDelivery::New(Box::new(RasterDelivery {
            id,
            file,
            input,
            source_digest: record.input.source_sha256.clone(),
            source_bytes: record.input.source_bytes,
            output: path,
            job,
            read,
            control,
            owner,
        })))
    }
}
pub(crate) struct StagedRasterDelivery {
    delivery: RasterDelivery,
    stage: StagedExport,
    sha256: String,
    bytes: u64,
}
impl RasterDelivery {
    pub fn run(self) -> Result<RasterDeliveryReceipt, SessionError> {
        self.stage()?.publish()
    }
    fn stopped(&self) -> bool {
        self.control.check_cancelled().is_err()
            || self.job.cancel_requested()
            || self.owner.as_ref().is_some_and(AgentExportBinding::stopped)
    }
    pub(crate) fn stage(self) -> Result<StagedRasterDelivery, SessionError> {
        let prepared = (|| {
            self.job.start_unless_cancelled(&|| self.stopped())?;
            // StagedExport pins the destination identity and content at creation,
            // then verifies that exact basis before issuing any overwrite.
            let stage = StagedExport::new(&self.output, &self.control).map_err(err)?;
            if self.output.try_exists().map_err(err)?
                && fs::metadata(&self.output).map_err(err)?.len() == self.source_bytes
                && carto_data::raster_prepare::source_digest(&self.output, &self.control)?
                    == self.source_digest
            {
                return Err(err(
                    "A prepared raster cannot overwrite its original source snapshot",
                ));
            }
            let mut source = fs::File::open(self.file.path()).map_err(err)?;
            let mut dest = fs::File::create_new(stage.main()).map_err(err)?;
            let mut hash = Sha256::new();
            let mut total = 0u64;
            let mut buffer = vec![0; 256 * 1024];
            loop {
                self.read.check()?;
                let n = source.read(&mut buffer).map_err(err)?;
                if n == 0 {
                    break;
                }
                dest.write_all(&buffer[..n]).map_err(err)?;
                hash.update(&buffer[..n]);
                total += n as u64;
                self.job.progress(
                    "Verify and stage GeoTIFF",
                    total,
                    Some(self.file.descriptor().bytes),
                );
            }
            dest.sync_all().map_err(err)?;
            drop(dest);
            let sha256 = format!("{:x}", hash.finalize());
            if sha256 != self.file.descriptor().sha256 || total != self.file.descriptor().bytes {
                return Err(err(
                    "Stored GeoTIFF differs from the published result; restore the exact file before exporting",
                ));
            }
            Ok((stage, sha256, total))
        })();
        match prepared {
            Ok((stage, sha256, bytes)) => Ok(StagedRasterDelivery {
                delivery: self,
                stage,
                sha256,
                bytes,
            }),
            Err(e) => self.job.finish(Err(e), vec![], None),
        }
    }
}
impl StagedRasterDelivery {
    pub(crate) fn publish(self) -> Result<RasterDeliveryReceipt, SessionError> {
        let Self {
            delivery,
            stage,
            sha256,
            bytes,
        } = self;
        let done = stage.publish_issued(
            || delivery.stopped(),
            |outputs, recovery, issued| {
                delivery.read.check().map_err(std::io::Error::other)?;
                check_target(&delivery.output, delivery.input.as_deref())
                    .map_err(std::io::Error::other)?;
                publication::issue_export(
                    delivery.owner.as_ref(),
                    Some(&delivery.job),
                    outputs,
                    recovery,
                    issued,
                )
            },
        );
        let outcome = publication::export_publication_result(
            &done,
            delivery.owner.as_ref(),
            Some(&delivery.job),
        );
        let result = outcome.map(|_| RasterDeliveryReceipt::Published {
            result_id: delivery.id,
            path: delivery.output,
            sha256,
            bytes,
        });
        publication::finish_legacy_export(delivery.job, result, Some(done))
    }
}
