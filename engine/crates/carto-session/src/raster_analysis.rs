//! Reusable analytical rasters. Worker-owned files and their source leases
//! remain private until one shared result publication takes ownership.
use crate::{
    JobHandle, JobId, JobRecord, JobTicket, Session, SessionError, TerrainAssetStore,
    derived_result::{self as result, *},
};
use carto_core::{
    Layer, LayerId, LayerKind, RasterSource, RasterStyle, Resampling,
    raster_preparation::*,
    terrain::{ManagedTerrainFile, TerrainSourceId},
};
use carto_data::raster_prepare::{PreparedRasterFile, RasterPreparationPlan};
use carto_terrain::TerrainReadControl;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
mod delivery;
mod source;
pub use carto_core::raster_preparation::RasterPreparation;
pub use delivery::*;
pub use source::*;

fn err(s: impl ToString) -> SessionError {
    SessionError::Other(s.to_string())
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PrepareRasterRequest {
    pub expected_revision: u64,
    pub operation_id: ResultId,
    pub name: String,
    pub input: RasterInput,
    pub spec: RasterPreparation,
    pub replace: Option<ResultId>,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct RasterPreview {
    pub result: DerivedResult,
    pub revision: u64,
    pub source_changed: bool,
    pub grid_changed: bool,
    pub preview_digest: String,
}
pub enum BeginRaster {
    New(Box<RasterWork>),
    Existing(Box<JobRecord>),
    Applied(ResultReceipt),
}
pub struct RasterWork {
    lease: ResultLease,
    job: PendingRasterJob,
    input: RasterSourceSnapshot,
    request: PrepareRasterRequest,
    old: Option<DerivedResult>,
    destination: Option<Layer>,
    parent: Option<ResultId>,
    measurement: carto_core::measurement::MeasurementPolicy,
    sig: String,
}
/// Dropping a queued sheet or an unaccepted preview cancels the private result.
struct PendingRasterJob(Option<JobHandle>);
impl Drop for PendingRasterJob {
    fn drop(&mut self) {
        if let Some(job) = self.0.take() {
            let _ = job.finish::<()>(Err(SessionError::Cancelled), vec![], None);
        }
    }
}
pub struct StagedRaster {
    work: RasterWork,
    plan: RasterPreparationPlan,
    stage: StagedResultAssets,
    layer: Layer,
    preview: RasterPreview,
}
struct ClosedRasterFiles;
impl StagedResult for ClosedRasterFiles {
    fn commit_stage(&mut self) -> Result<(), SessionError> {
        Ok(())
    }
    fn retain_stage(&mut self) {}
}
impl Session {
    pub fn begin_prepare_raster(
        &self,
        request: PrepareRasterRequest,
    ) -> Result<BeginRaster, SessionError> {
        self.begin_raster_for(request, false, false)
    }
    pub(crate) fn begin_raster_for(
        &self,
        request: PrepareRasterRequest,
        preview_only: bool,
        inline: bool,
    ) -> Result<BeginRaster, SessionError> {
        let sig = result::signature(&request)?;
        if request.operation_id.is_nil()
            || request.name.trim().is_empty()
            || request.name.len() > 256
            || request.name.chars().any(char::is_control)
        {
            return Err(err("Choose a result name and a nonempty operation ID"));
        }
        request.spec.validate().map_err(err)?;
        for r in self.project.derived_results.values() {
            if let Some(digest) = r.applied_runs.get(&request.operation_id) {
                if digest != &sig {
                    return Err(err("This operation ID was used for other parameters"));
                }
                return Ok(BeginRaster::Applied(ResultReceipt {
                    result_id: r.id,
                    operation_id: request.operation_id,
                }));
            }
        }
        if request.expected_revision != self.revision() {
            return Err(err(
                "The document changed. Review the current source and grid before preparing again.",
            ));
        }
        let input = self.snapshot_raster_input(request.input)?;
        let old = request
            .replace
            .map(|id| {
                self.project
                    .derived_results
                    .get(&id)
                    .cloned()
                    .ok_or_else(|| err("The raster result to refresh was removed"))
            })
            .transpose()?;
        let mut sources = vec![request.input.layer];
        let destination = if let Some(old) = &old {
            let DerivedOperation::PrepareRasterV1 { record } = &old.recipe.parameters else {
                return Err(err("Choose a prepared raster to refresh"));
            };
            if old.recipe.sources[0].layer_id != request.input.layer
                || record.terrain.as_ref().map(|t| t.source_id) != request.input.terrain_source
            {
                return Err(err(
                    "Refresh uses the original source. Create a new prepared raster for a different source.",
                ));
            }
            let id = old.outputs[0]
                .layer_id
                .ok_or_else(|| err("The result lost its layer identity"))?;
            if id == request.input.layer {
                return Err(err("A raster cannot refresh from its own output"));
            }
            let layer = self
                .project
                .layer(id)
                .filter(|l| matches!(l.kind, LayerKind::Raster { .. }))
                .cloned()
                .ok_or_else(|| err("The original output layer was removed"))?;
            old.outputs[0].validate_live_layer(&layer).map_err(err)?;
            sources.push(id);
            Some(layer)
        } else {
            None
        };
        let parent = self
            .project
            .derived_results
            .values()
            .find(|r| {
                r.outputs
                    .iter()
                    .any(|o| o.layer_id == Some(request.input.layer))
            })
            .map(|r| r.id);
        let lease = self.capture_result_lease(sources, TerrainReadControl::new(256 << 20)?)?;
        let job = match self.register_analysis_job(
            &lease,
            request.input.layer,
            request.operation_id,
            &sig,
            [
                "data.raster.preview_preparation",
                "data.raster.apply_preparation",
            ],
            format!("Prepare {}", request.name),
            preview_only,
            inline,
        )? {
            JobTicket::Existing(r) => return Ok(BeginRaster::Existing(Box::new(r))),
            JobTicket::New(job) => job,
        };
        Ok(BeginRaster::New(Box::new(RasterWork {
            lease,
            job: PendingRasterJob(Some(job)),
            input,
            request,
            old,
            destination,
            parent,
            measurement: self.measurement_policy().policy,
            sig,
        })))
    }
    pub fn commit_prepared_raster(
        &mut self,
        prepared: StagedRaster,
        accepted: &str,
    ) -> Result<ResultReceipt, SessionError> {
        let StagedRaster {
            mut work,
            plan,
            stage,
            layer,
            preview,
        } = prepared;
        let job = work
            .job
            .0
            .take()
            .ok_or_else(|| err("Missing raster preparation job"))?;
        let receipt = ResultReceipt {
            result_id: preview.result.id,
            operation_id: preview.result.run_id,
        };
        let result = (|| {
            if accepted != preview.preview_digest {
                return Err(err("The reviewed grid does not match this preparation"));
            }
            self.publish_derived_result(
                &work.lease,
                preview.result,
                vec![layer],
                Box::new(ClosedRasterFiles),
                Some(stage),
                || Ok(plan.check_identity()?),
            )?;
            Ok(receipt)
        })();
        let value = result.as_ref().ok().map(|r| serde_json::json!(r));
        job.finish(result, Vec::new(), value)
    }
}
impl RasterWork {
    pub fn job_id(&self) -> Option<&JobId> {
        self.job.0.as_ref().map(JobHandle::id)
    }
    pub fn prepare(mut self) -> Result<StagedRaster, SessionError> {
        let job = self
            .job
            .0
            .take()
            .ok_or_else(|| err("Missing preparation job"))?;
        let control = self.lease.control().clone();
        let result = (|| {
            job.start_unless_cancelled(&|| control.check_cancelled().is_err())?;
            job.progress("Inspect source and destination grid", 0, None);
            let plan = self.input.inspect(self.request.spec.clone(), &control)?;
            let store = TerrainAssetStore::new();
            let root = store.root()?;
            let file = plan.execute(root.path(), u64::MAX, &control, &|f| {
                job.progress(
                    "Warp and verify raster cells",
                    (f * 1000.) as u64,
                    Some(1000),
                );
            })?;
            job.progress("Install private GeoTIFF and source snapshot", 0, None);
            self.stage(plan, file, store)
        })();
        match result {
            Ok(mut r) => {
                job.progress("Review prepared grid", 1, Some(1));
                r.work.job.0 = Some(job);
                Ok(r)
            }
            Err(e) => job.finish(
                Err(if control.check_cancelled().is_err() {
                    SessionError::Cancelled
                } else {
                    e
                }),
                vec![],
                None,
            ),
        }
    }
    fn stage(
        self,
        plan: RasterPreparationPlan,
        file: PreparedRasterFile,
        store: TerrainAssetStore,
    ) -> Result<StagedRaster, SessionError> {
        let run = self.request.operation_id;
        let ctl = self.lease.control();
        let source = self
            .input
            .hold
            .as_ref()
            .map(|h| h.descriptor().clone())
            .unwrap_or_else(|| ManagedTerrainFile {
                path: format!("assets/sources/{}.tif", plan.info.source_sha256),
                sha256: plan.info.source_sha256.clone(),
                bytes: plan.info.source_bytes,
            });
        let dest = ManagedTerrainFile {
            path: format!("assets/rasters/{}.tif", file.sha256),
            sha256: file.sha256.clone(),
            bytes: file.bytes,
        };
        let mut installs = vec![dest.clone()];
        if self.input.hold.is_none() {
            store.import_file(&file.snapshot, Some(&source), ctl)?;
            installs.push(source.clone());
        }
        store.import_file(&file.file, Some(&dest), ctl)?;
        let layer_source = RasterSource::File {
            path: dest.path.clone().into(),
            managed: Some(dest.clone()),
        };
        let out = if let Some(mut old) = self.destination.clone() {
            let LayerKind::Raster { source, .. } = &mut old.kind else {
                return Err(err("The output is no longer a raster"));
            };
            *source = layer_source;
            old
        } else {
            let mut out = Layer::raster(
                &self.request.name,
                layer_source,
                RasterStyle {
                    resampling: match plan.spec().meaning {
                        RasterMeaning::Categorical => Resampling::Nearest,
                        RasterMeaning::Continuous => Resampling::Bilinear,
                    },
                    ..Default::default()
                },
            );
            out.id = LayerId(run);
            out
        };
        let size = plan.info.grid.size;
        let records = u64::from(size[0]) * u64::from(size[1]);
        let mut applied = self
            .old
            .as_ref()
            .map(|r| r.applied_runs.clone())
            .unwrap_or_default();
        applied.insert(run, self.sig.clone());
        let mut warnings = Vec::new();
        for info in &plan.info.bands {
            if !info.omitted_metadata.is_empty() {
                warnings.push(format!(
                    "Source band {} auxiliary metadata omitted: {}.",
                    info.source_band,
                    info.omitted_metadata.join(", ")
                ));
            }
        }
        for (i, band) in file.samples.iter().enumerate() {
            if band.valid == 0 {
                warnings.push(format!(
                    "Output band {} has no valid cells on this grid.",
                    i + 1
                ))
            }
            if band.rounded > 0 {
                warnings.push(format!(
                    "Output band {} rounded {} samples with maximum absolute loss {}.",
                    i + 1,
                    band.rounded,
                    band.max_rounding_error
                ))
            }
        }
        let source_changed = self
            .old
            .as_ref()
            .is_some_and(|r| r.recipe.sources[0].content_sha256 != source.sha256);
        let grid_changed = self.old.as_ref().is_some_and(|r| {
            matches!(&r.recipe.parameters, DerivedOperation::PrepareRasterV1 { record }
                if record.spec.grid != plan.spec().grid)
        });
        let record = RasterPreparationRecord {
            spec: plan.spec().clone(),
            input: plan.info.clone(),
            terrain: self.input.terrain.clone(),
            samples: file.samples.clone(),
        };
        let schema = record
            .spec
            .bands
            .iter()
            .enumerate()
            .map(|(i, n)| DerivedField {
                name: format!("band_{}_source_{}", i + 1, n),
                data_type: format!("{:?}", record.spec.output_type),
            })
            .collect();
        let result = DerivedResult {
            id: self.request.replace.unwrap_or(run),
            run_id: run,
            applied_runs: applied,
            name: out.name.clone(),
            warnings,
            recipe: DerivedRecipe {
                version: 1,
                parameters: DerivedOperation::PrepareRasterV1 {
                    record: Box::new(record),
                },
                measurement: self.measurement.clone(),
                sources: vec![DerivedSource {
                    layer_id: self.request.input.layer,
                    content_sha256: source.sha256.clone(),
                    crs: plan.info.source_crs.to_auth_string(),
                    snapshot: DerivedStorage::File {
                        file: source.clone(),
                    },
                    parent_result: self.parent,
                }],
            },
            outputs: vec![DerivedOutput {
                role: "grid".into(),
                layer_id: Some(out.id),
                content_sha256: dest.sha256.clone(),
                storage: DerivedStorage::File { file: dest.clone() },
                records,
                schema,
                lineage: DerivedLineage::SourceSet,
            }],
        };
        result.validate().map_err(err)?;
        // Verify the full original input on the worker. A pinned device/inode and
        // change stamp is rechecked inside reversible publication at acceptance.
        plan.check_source(ctl)?;
        let rev = self.lease.revision();
        let digest = result::signature(&(&result, rev))?;
        let preview = RasterPreview {
            result,
            revision: rev,
            source_changed,
            grid_changed,
            preview_digest: digest,
        };
        Ok(StagedRaster {
            work: self,
            plan,
            stage: StagedResultAssets {
                store,
                files: installs,
            },
            layer: out,
            preview,
        })
    }
}
impl StagedRaster {
    pub fn preview(&self) -> &RasterPreview {
        &self.preview
    }
    pub fn finish_preview(mut self) -> Result<RasterPreview, SessionError> {
        let j = self
            .work
            .job
            .0
            .take()
            .ok_or_else(|| err("Missing raster preparation job"))?;
        self.work.lease.control().check_cancelled()?;
        let receipt =
            serde_json::json!({"preview_digest":self.preview.preview_digest,"published":false});
        j.finish(Ok(self.preview), vec![], Some(receipt))
    }
    pub fn discard(mut self) {
        self.work.lease.control().cancel();
        if let Some(j) = self.work.job.0.take() {
            let _ = j.finish::<()>(Err(SessionError::Cancelled), vec![], None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use carto_core::{Bbox, Crs};
    fn fixture() -> (tempfile::TempDir, Session, PrepareRasterRequest) {
        let dir = tempfile::tempdir().unwrap();
        let name = "input.tif";
        let path = dir.path().join(name);
        std::fs::copy(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../../testdata/catalog-fixtures/raster/dem-nodata.tif"),
            &path,
        )
        .unwrap();
        let mut s = Session::new("Raster analysis");
        let source = s
            .import_raster(&path, Some("DEM"))
            .unwrap()
            .id
            .parse()
            .unwrap();
        let req = PrepareRasterRequest {
            operation_id: ResultId::new_v4(),
            expected_revision: s.revision(),
            input: RasterInput {
                layer: source,
                terrain_source: None,
            },
            name: "Cropped heights".into(),
            replace: None,
            spec: RasterPreparation {
                grid: RasterGrid {
                    crs: Crs::WGS84,
                    origin: [10., 50.08],
                    resolution: [0.01, 0.01],
                    extent: Bbox::new(10.01, 50.01, 10.04, 50.04),
                },
                bands: vec![1],
                meaning: RasterMeaning::Continuous,
                resampling: Some(RasterInterpolation::Nearest),
                output_type: RasterSampleType::Float64,
                output_nodata: RasterMissing::Nan,
                values: RasterValueMode::PreserveRaw,
                alpha: RasterAlphaPolicy::Separate,
                allow_rounding: false,
                polygon_wkt: None,
            },
        };
        (dir, s, req)
    }
    fn prepare(s: &Session, r: PrepareRasterRequest) -> StagedRaster {
        let BeginRaster::New(w) = s.begin_prepare_raster(r).unwrap() else {
            panic!("expected new job")
        };
        w.prepare().unwrap()
    }
    #[test]
    fn raster_analysis_agent_rechecks_stop_before_map_and_external_publication() {
        use crate::{AgentRunControl, InvokeRequest, Outcome, PreparedInvocation};
        use serde_json::json;
        fn stage(
            s: &mut Session,
            run: &AgentRunControl,
            request: InvokeRequest,
        ) -> crate::analysis_invocation::CompletedAnalysisInvocation {
            let call = match s.prepare_agent_invocation(run, request.clone()) {
                PreparedInvocation::Complete(report) => {
                    let value = report.into_outcome();
                    let Outcome::NeedsApproval { approval_id, .. } = value else {
                        panic!("{value:?}")
                    };
                    s.grant_agent_approval(run, &approval_id).unwrap();
                    s.prepare_agent_invocation(
                        run,
                        InvokeRequest {
                            approval_id: Some(approval_id),
                            ..request
                        },
                    )
                }
                other => other,
            };
            let PreparedInvocation::Analysis(worker) = call else {
                panic!("Expected private analysis worker")
            };
            worker.run().unwrap_or_else(|e| panic!("{}", e.to_json()))
        }
        let (dir, mut s, req) = fixture();
        let doc = s.document_id().to_string();
        let run = s.begin_agent_run(&doc).unwrap();
        let pre = InvokeRequest::new("data.raster.preview_preparation", json!({"request":req}));
        let outcome = stage(&mut s, &run, pre).finish(&mut s).into_outcome();
        let Outcome::Success { result, .. } = outcome else {
            panic!("{outcome:?}")
        };
        let apply = InvokeRequest::new(
            "data.raster.apply_preparation",
            json!({"request":req,"preview_digest":result["preview"]["preview_digest"]}),
        );
        let private = stage(&mut s, &run, apply);
        run.stop();
        assert!(matches!(
            private.finish(&mut s).outcome(),
            Outcome::Cancelled { .. }
        ));
        assert_eq!(s.revision(), req.expected_revision);
        assert!(s.project.derived_results.is_empty());

        let private = prepare(
            &s,
            PrepareRasterRequest {
                operation_id: ResultId::new_v4(),
                ..req
            },
        );
        let digest = private.preview.preview_digest.clone();
        let id = s
            .commit_prepared_raster(private, &digest)
            .unwrap()
            .result_id;
        let destination = dir.path().join("reviewed.tif");
        let export = InvokeRequest::new(
            "data.raster.export",
            json!({"result_id":id,"expected_revision":s.revision(),"path":destination}),
        );
        let run = s.begin_agent_run(&doc).unwrap();
        let private = stage(&mut s, &run, export.clone());
        assert!(!destination.exists());
        run.stop();
        assert!(matches!(
            private.finish(&mut s).outcome(),
            Outcome::Cancelled { .. }
        ));
        assert!(!destination.exists());
        let run = s.begin_agent_run(&doc).unwrap();
        let outcome = stage(&mut s, &run, export).finish(&mut s).into_outcome();
        assert!(matches!(outcome, Outcome::Success { .. }), "{outcome:?}");
        assert!(destination.is_file());
    }
    #[test]
    fn raster_analysis_publishes_managed_files_atomically_and_reopens_without_source() {
        let (dir, mut session, request) = fixture();
        let stage = prepare(&session, request.clone());
        let preview = stage.preview().clone();
        assert!(session.inspect_results().is_empty());
        let before = session.revision();
        let rec = session
            .commit_prepared_raster(stage, &preview.preview_digest)
            .unwrap();
        assert_eq!(session.revision(), before + 1);
        let id = rec.result_id;
        let out = preview.result.outputs[0].layer_id.unwrap();
        assert!(session.project.layer(out).is_some());
        assert!(matches!(
            session
                .snapshot_result_status(id)
                .unwrap()
                .read(&TerrainReadControl::new(32 << 20).unwrap())
                .unwrap()
                .source,
            ResultSourceState::Current
        ));
        session.undo().unwrap();
        assert!(session.inspect_results().is_empty());
        assert!(session.project.layer(out).is_none());
        let file = dir.path().join("Prepared.bcarto");
        session.save_package(&file).unwrap();
        for asset in preview.result.storages() {
            let DerivedStorage::File { file: stored } = asset else {
                panic!("not an analytical file")
            };
            assert!(!file.join(&stored.path).exists());
        }
        session.redo().unwrap();
        session.save_package(&file).unwrap();
        std::fs::remove_file(dir.path().join("input.tif")).unwrap();
        let saved = Session::open_package(&file).unwrap();
        assert_eq!(saved.project.schema_version, 20);
        let manifest: serde_json::Value =
            serde_json::from_slice(&std::fs::read(file.join("manifest.json")).unwrap()).unwrap();
        assert_eq!(manifest["schema_version"], 20);
        let mut forged = serde_json::to_value(&saved.project).unwrap();
        let schema = jsonschema::validator_for(&carto_core::schema::project().to_value()).unwrap();
        assert!(schema.is_valid(&forged));
        for wrong in [18, 19, 21] {
            forged["schema_version"] = wrong.into();
            assert!(!schema.is_valid(&forged));
            assert!(serde_json::from_value::<carto_core::Project>(forged.clone()).is_err());
        }
        assert_eq!(saved.inspect_results(), vec![&preview.result]);
        assert!(matches!(
            saved.begin_prepare_raster(request).unwrap(),
            BeginRaster::Applied(_)
        ));
        assert!(matches!(
            saved
                .snapshot_result_status(id)
                .unwrap()
                .read(&TerrainReadControl::new(32 << 20).unwrap())
                .unwrap()
                .source,
            ResultSourceState::Unavailable { .. }
        ));
        for asset in preview.result.storages() {
            let DerivedStorage::File { file: stored } = asset else {
                unreachable!()
            };
            assert_eq!(
                std::fs::metadata(file.join(&stored.path)).unwrap().len(),
                stored.bytes
            );
        }
        let LayerKind::Raster {
            source:
                RasterSource::File {
                    managed: Some(ref managed),
                    ..
                },
            ..
        } = saved.project.layer(out).unwrap().kind
        else {
            panic!("missing managed grid")
        };
        let source = saved
            .terrain_assets
            .require(std::slice::from_ref(managed))
            .unwrap();
        assert_eq!(
            carto_data::raster_prepare::inspect_source(
                source[0].path(),
                &TerrainReadControl::new(32 << 20).unwrap()
            )
            .unwrap()
            .size,
            [3, 3]
        );
    }
    #[test]
    fn raster_analysis_delivery_preserves_original_on_relink_and_on_reopen_after_removal() {
        let (dir, mut session, r) = fixture();
        let original = dir.path().join("input.tif");
        let bytes = std::fs::read(&original).unwrap();
        let stage = prepare(&session, r.clone());
        let digest = stage.preview.preview_digest.clone();
        let id = session
            .commit_prepared_raster(stage, &digest)
            .unwrap()
            .result_id;
        let different_name = dir.path().join("linked-again.tif");
        std::fs::copy(&original, &different_name).unwrap();
        let layer = session.project.layer_mut(r.input.layer).unwrap();
        let LayerKind::Raster {
            source: RasterSource::File { path, .. },
            ..
        } = &mut layer.kind
        else {
            unreachable!()
        };
        *path = different_name;
        fn export(
            s: &Session,
            id: ResultId,
            path: PathBuf,
        ) -> Result<RasterDeliveryReceipt, SessionError> {
            let BeginRasterDelivery::New(run) = s.begin_raster_delivery(
                id,
                s.revision(),
                path,
                Default::default(),
                TerrainReadControl::new(32 << 20)?,
                true,
            )?
            else {
                unreachable!()
            };
            run.run()
        }
        assert!(export(&session, id, original.clone()).is_err());
        session.remove_layer(&r.input.layer.to_string()).unwrap();
        let pkg = dir.path().join("Removed.bcarto");
        session.save_package(&pkg).unwrap();
        let reopened = Session::open_package(&pkg).unwrap();
        assert!(export(&reopened, id, original.clone()).is_err());
        assert_eq!(bytes, std::fs::read(original).unwrap());
        assert!(matches!(
            export(&reopened, id, dir.path().join("New.tif")).unwrap(),
            RasterDeliveryReceipt::Published { .. }
        ));
    }

    #[test]
    fn raster_analysis_refuses_redirected_output_uuid_or_file_on_reopen_and_refresh() {
        let (dir, mut s, r) = fixture();
        let grid = prepare(&s, r.clone());
        let digest = grid.preview.preview_digest.clone();
        let id = s.commit_prepared_raster(grid, &digest).unwrap().result_id;
        let pkg = dir.path().join("Original.bcarto");
        s.save_package(&pkg).unwrap();
        let json = pkg.join("project.json");
        let doc: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&json).unwrap()).unwrap();
        let mut wrong = doc.clone();
        wrong["derived_results"][id.to_string()]["outputs"][0]["layer_id"] =
            serde_json::json!(r.input.layer);
        std::fs::write(&json, wrong.to_string()).unwrap();
        assert!(Session::open_package(&pkg).is_err());

        let mut wrong = doc;
        let layer = wrong["layers"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|l| l["id"] == id.to_string())
            .unwrap();
        layer["source"]["path"] = "other.tif".into();
        std::fs::write(&json, wrong.to_string()).unwrap();
        assert!(Session::open_package(&pkg).is_err());

        let layer = s.project.layer_mut(LayerId(id)).unwrap();
        let LayerKind::Raster {
            source: RasterSource::File { path, .. },
            ..
        } = &mut layer.kind
        else {
            unreachable!()
        };
        *path = "other.tif".into();
        assert!(s.project_json().is_err());
        assert!(
            s.begin_prepare_raster(PrepareRasterRequest {
                expected_revision: s.revision(),
                operation_id: ResultId::new_v4(),
                replace: Some(id),
                ..r
            })
            .is_err()
        );
    }

    #[test]
    fn raster_analysis_refreshes_same_layer_after_changed_samples_and_undo_restores_original_grid()
    {
        let (dir, mut session, first) = fixture();
        let initial = prepare(&session, first.clone());
        let original = initial.preview.result.clone();
        let reviewed = initial.preview.preview_digest.clone();
        let id = session
            .commit_prepared_raster(initial, &reviewed)
            .unwrap()
            .result_id;
        let input = gdal::Dataset::open_ex(
            dir.path().join("input.tif"),
            gdal::DatasetOptions {
                open_flags: gdal::GdalOpenFlags::GDAL_OF_RASTER
                    | gdal::GdalOpenFlags::GDAL_OF_UPDATE,
                ..Default::default()
            },
        )
        .unwrap();
        // Column 1, row 4 is the top left sample in the original 3×3 crop.
        input
            .rasterband(1)
            .unwrap()
            .write(
                (1, 4),
                (1, 1),
                &mut gdal::raster::Buffer::new((1, 1), vec![-7f32]),
            )
            .unwrap();
        input.close().unwrap();
        let next = PrepareRasterRequest {
            expected_revision: session.revision(),
            operation_id: ResultId::new_v4(),
            replace: Some(id),
            ..first
        };
        let change = prepare(&session, next);
        let preview = change.preview.clone();
        assert!(preview.source_changed && !preview.grid_changed);
        assert_eq!(
            original.outputs[0].layer_id,
            preview.result.outputs[0].layer_id
        );
        assert_ne!(
            original.outputs[0].content_sha256,
            preview.result.outputs[0].content_sha256
        );
        assert_eq!(session.inspect_results(), vec![&original]);
        session
            .commit_prepared_raster(change, &preview.preview_digest)
            .unwrap();
        session.undo().unwrap();
        assert_eq!(session.inspect_results(), vec![&original]);
        session.redo().unwrap();
        let file = dir.path().join("Refreshed.bcarto");
        session.save_package(&file).unwrap();
        let saved = Session::open_package(&file).unwrap();
        assert_eq!(saved.inspect_results(), vec![&preview.result]);
    }

    #[test]
    fn raster_analysis_delivery_replays_only_the_bound_generation_and_exact_destination() {
        let (dir, mut session, r) = fixture();
        let stage = prepare(&session, r.clone());
        let digest = stage.preview().preview_digest.clone();
        let id = session
            .commit_prepared_raster(stage, &digest)
            .unwrap()
            .result_id;
        let request = crate::JobRequest {
            idempotency_key: Some("qa-exact-export".into()),
            label: None,
        };
        let target = dir.path().join("export.tif");
        let begin = |s: &Session, path: &std::path::Path, req: crate::JobRequest| {
            s.begin_raster_delivery(
                id,
                s.revision(),
                path.into(),
                req,
                TerrainReadControl::new(32 << 20).unwrap(),
                true,
            )
        };
        let BeginRasterDelivery::New(work) = begin(&session, &target, request.clone()).unwrap()
        else {
            panic!("expected first job")
        };
        let other = dir.path().join("other.tif");
        assert!(begin(&session, &other, request.clone()).is_err());
        work.run().unwrap();
        assert!(matches!(
            begin(&session, &target, request.clone()).unwrap(),
            BeginRasterDelivery::Previous(RasterDeliveryReceipt::PreviousJob {
                state_name: crate::JobState::Completed,
                ..
            })
        ));
        assert!(begin(&session, &other, request.clone()).is_err());
        assert!(!other.exists());
        let before = std::fs::read(&target).unwrap();
        let second = PrepareRasterRequest {
            replace: Some(id),
            operation_id: ResultId::new_v4(),
            expected_revision: session.revision(),
            ..r
        };
        let stage = prepare(&session, second);
        let digest = stage.preview().preview_digest.clone();
        session.commit_prepared_raster(stage, &digest).unwrap();
        assert!(begin(&session, &target, request).is_err());
        assert_eq!(std::fs::read(&target).unwrap(), before);
        let foreign = crate::JobRequest {
            idempotency_key: Some("import-key".into()),
            label: None,
        };
        let JobTicket::New(import) = session
            .register_job(crate::JobSpec::import(
                "data.vector.import",
                foreign.clone(),
            ))
            .unwrap()
        else {
            panic!("new import")
        };
        import.finish(Ok(()), vec![], None).unwrap();
        assert!(begin(&session, &other, foreign).is_err());
        assert!(!other.exists());
    }
    #[test]
    fn raster_analysis_capabilities_preview_apply_export_and_retry() {
        use crate::{InvokeRequest, Outcome};
        use serde_json::{Value, json};
        fn call(s: &mut Session, id: &str, args: Value) -> Value {
            let req = InvokeRequest::new(id, args);
            let owner = s.begin_agent_run(&s.document_id().to_string()).unwrap();
            let mut out = s.invoke_agent_controlled(&owner, req.clone());
            if let Outcome::NeedsApproval { approval_id, .. } = out {
                s.grant_agent_approval(&owner, &approval_id).unwrap();
                out = s.invoke_agent_controlled(
                    &owner,
                    InvokeRequest {
                        approval_id: Some(approval_id),
                        ..req
                    },
                );
            }
            if let Outcome::Success { result, .. } = out {
                result
            } else {
                panic!("{id}: {out:?}")
            }
        }
        let (dir, mut s, r) = fixture();
        let list = call(&mut s, "data.raster.list_inputs", json!({}));
        assert_eq!(list[0]["input"], json!(r.input));
        let header = call(
            &mut s,
            "data.raster.describe_source",
            json!({"input":r.input}),
        );
        assert_eq!(header["header"]["size"], json!([8, 8]));
        let estimate = call(
            &mut s,
            "data.raster.check_grid",
            json!({"input":r.input,"spec":r.spec}),
        );
        assert_eq!(estimate["info"]["grid"]["size"], json!([3, 3]));
        let p = call(
            &mut s,
            "data.raster.preview_preparation",
            json!({"request":r}),
        );
        let args = json!({"request":r,"preview_digest":p["preview"]["preview_digest"]});
        let applied = call(&mut s, "data.raster.apply_preparation", args.clone());
        assert_eq!(applied, call(&mut s, "data.raster.apply_preparation", args));
        let id = applied["receipt"]["result_id"].as_str().unwrap();
        s.set_layer_assistant_protected(id, true).unwrap();
        let rev = s.revision();
        let refresh = PrepareRasterRequest {
            expected_revision: rev,
            replace: Some(id.parse().unwrap()),
            operation_id: ResultId::new_v4(),
            ..r
        };
        let check = call(
            &mut s,
            "data.raster.preview_preparation",
            json!({"request":refresh}),
        );
        let owner = s.begin_agent_run(&s.document_id().to_string()).unwrap();
        let req = InvokeRequest::new(
            "data.raster.apply_preparation",
            json!({"request":refresh,"preview_digest":check["preview"]["preview_digest"]}),
        );
        assert!(matches!(
            s.invoke_agent_controlled(&owner, req),
            Outcome::NeedsApproval { .. }
        ));
        assert_eq!(s.revision(), rev);
        let tiff = dir.path().join("Delivered.tif");
        std::fs::write(&tiff, b"previous deliverable").unwrap();
        let delivery = call(
            &mut s,
            "data.raster.export",
            json!({"result_id":id,"expected_revision":rev,"path":tiff}),
        );
        assert_eq!(delivery["state"], "published");
        assert_eq!(
            delivery["sha256"],
            p["preview"]["result"]["outputs"][0]["content_sha256"]
        );
        assert_eq!(
            carto_data::raster_prepare::source_digest(
                &tiff,
                &TerrainReadControl::new(32 << 20).unwrap()
            )
            .unwrap(),
            delivery["sha256"]
        );
        assert_eq!(s.revision(), rev);
        let side = tiff.with_extension("tif.aux.xml");
        std::fs::write(&side, b"existing metadata").unwrap();
        assert!(
            s.begin_raster_delivery(
                id.parse().unwrap(),
                rev,
                tiff.clone(),
                Default::default(),
                TerrainReadControl::new(32 << 20).unwrap(),
                true
            )
            .is_err()
        );
        assert!(
            s.begin_raster_delivery(
                id.parse().unwrap(),
                rev,
                dir.path().join("input.tif"),
                Default::default(),
                TerrainReadControl::new(32 << 20).unwrap(),
                true
            )
            .is_err()
        );
        assert_eq!(std::fs::read(side).unwrap(), b"existing metadata");
    }
    #[test]
    fn raster_analysis_stop_stale_unreviewed_refresh_and_read_only_preserve_committed_grid() {
        let (dir, mut s, r) = fixture();
        let stage = prepare(&s, r.clone());
        let digest = stage.preview.preview_digest.clone();
        let receipt = s.commit_prepared_raster(stage, &digest).unwrap();
        let original = s.project_json().unwrap();
        let next = || PrepareRasterRequest {
            operation_id: ResultId::new_v4(),
            replace: Some(receipt.result_id),
            expected_revision: r.expected_revision + 1,
            ..r.clone()
        };
        let staged = prepare(&s, next());
        let job = staged.work.job_id().unwrap().to_string();
        assert!(s.jobs().cancel(&job).unwrap());
        let digest = staged.preview.preview_digest.clone();
        assert!(s.commit_prepared_raster(staged, &digest).is_err());
        let staged = prepare(&s, next());
        assert!(s.commit_prepared_raster(staged, "wrong digest").is_err());
        let staged = prepare(&s, next());
        let digest = staged.preview.preview_digest.clone();
        std::fs::write(dir.path().join("input.tif"), b"replacement file").unwrap();
        assert!(s.commit_prepared_raster(staged, &digest).is_err());
        assert_eq!(s.project_json().unwrap(), original);
        assert!(matches!(
            s.snapshot_result_status(receipt.result_id)
                .unwrap()
                .read(&TerrainReadControl::new(32 << 20).unwrap())
                .unwrap()
                .source,
            ResultSourceState::Stale { .. }
        ));
        s.set_terrain_edit_permission(false);
        assert!(s.begin_prepare_raster(next()).is_err());
        assert_eq!(s.project_json().unwrap(), original);
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum RasterRunOutcome {
    Preview {
        preview: Box<RasterPreview>,
    },
    Applied {
        receipt: ResultReceipt,
    },
    ExistingJob {
        id: String,
        state: crate::JobState,
        diagnostic: Option<String>,
    },
}
#[derive(JsonSchema)]
#[allow(dead_code)]
pub(crate) struct RasterSchemas {
    pub input: RasterInput,
    pub inputs: Vec<RasterChoice>,
    pub header: RasterHeader,
    pub estimate: RasterEstimate,
    pub request: PrepareRasterRequest,
    pub run: RasterRunOutcome,
    pub delivery: RasterDeliveryReceipt,
}
#[derive(JsonSchema)]
#[allow(dead_code)]
pub struct RasterHeader {
    pub revision: u64,
    pub header: carto_data::raster_prepare::RasterSourceInfo,
}
#[derive(JsonSchema)]
#[allow(dead_code)]
pub struct RasterEstimate {
    pub revision: u64,
    pub info: PreparedRasterInfo,
}
