//! Native raster inspection and private, cancellable result preparation.
use crate::{Engine, EngineError, NativeEditAdmission, TerrainOperationControl};
use carto_session::raster_analysis as raster;
use serde::Serialize;
use std::sync::{Arc, Mutex};

fn fail(s: impl ToString) -> EngineError {
    EngineError::Failed(s.to_string())
}
fn json<T: Serialize>(s: T) -> Result<String, EngineError> {
    serde_json::to_string(&s).map_err(fail)
}
#[derive(uniffi::Object)]
pub struct RasterPrepareOperation {
    work: Mutex<Option<Box<raster::RasterWork>>>,
    job_id: Option<String>,
    applied: Option<String>,
}
#[uniffi::export]
impl RasterPrepareOperation {
    pub fn job_id(&self) -> Option<String> {
        self.job_id.clone()
    }
    pub fn applied_receipt(&self) -> Option<String> {
        self.applied.clone()
    }
    pub fn prepare(&self) -> Result<Arc<PreparedAnalysisRaster>, EngineError> {
        let work = self
            .work
            .lock()
            .map_err(fail)?
            .take()
            .ok_or_else(|| fail("This request has already settled or is already running."))?;
        let stage = work.prepare()?;
        Ok(Arc::new(PreparedAnalysisRaster {
            preview: json(stage.preview())?,
            stage: Mutex::new(Some(stage)),
        }))
    }
}
#[derive(uniffi::Object)]
pub struct PreparedAnalysisRaster {
    stage: Mutex<Option<raster::StagedRaster>>,
    preview: String,
}
impl PreparedAnalysisRaster {
    fn take(&self) -> Result<raster::StagedRaster, EngineError> {
        self.stage
            .lock()
            .map_err(fail)?
            .take()
            .ok_or_else(|| fail("This raster preview was already used"))
    }
}
#[uniffi::export]
impl PreparedAnalysisRaster {
    pub fn preview_json(&self) -> String {
        self.preview.clone()
    }
    pub fn discard(&self) -> Result<(), EngineError> {
        self.take()?.discard();
        Ok(())
    }
}
#[uniffi::export]
impl Engine {
    pub fn raster_preparation_inputs(&self) -> Result<String, EngineError> {
        self.with(|s| Ok(serde_json::to_string(&s.raster_preparation_inputs())?))
    }
    pub fn prepared_raster_results(&self) -> Result<String, EngineError> {
        self.with(|s| {
            Ok(serde_json::to_string(
                &s.result_summaries()
                    .into_iter()
                    .filter(|r| r.operation == "prepare_raster_v1")
                    .collect::<Vec<_>>(),
            )?)
        })
    }
    pub fn inspect_preparation_source(
        &self,
        input_json: String,
        control: Arc<TerrainOperationControl>,
    ) -> Result<String, EngineError> {
        let input = serde_json::from_str(&input_json).map_err(fail)?;
        let source = self.with(|s| s.snapshot_raster_input(input))?;
        json(
            serde_json::json!({"revision":source.revision,"header":source.header(&control.control)?}),
        )
    }
    pub fn estimate_raster_preparation(
        &self,
        input_json: String,
        spec_json: String,
        control: Arc<TerrainOperationControl>,
    ) -> Result<String, EngineError> {
        let input = serde_json::from_str(&input_json).map_err(fail)?;
        let spec = serde_json::from_str(&spec_json).map_err(fail)?;
        let source = self.with(|s| s.snapshot_raster_input(input))?;
        json(
            serde_json::json!({"revision":source.revision,"info":source.inspect(spec,&control.control)?.info}),
        )
    }
    pub fn begin_prepare_raster(
        &self,
        request_json: String,
    ) -> Result<Arc<RasterPrepareOperation>, EngineError> {
        let r = serde_json::from_str(&request_json).map_err(fail)?;
        let (work, job_id, applied) = match self.with(|s| s.begin_prepare_raster(r))? {
            raster::BeginRaster::Applied(rec) => (None, None, Some(json(rec)?)),
            raster::BeginRaster::Existing(j) => (None, Some(j.id.to_string()), None),
            raster::BeginRaster::New(work) => {
                let id = work.job_id().map(ToString::to_string);
                (Some(work), id, None)
            }
        };
        Ok(Arc::new(RasterPrepareOperation {
            work: Mutex::new(work),
            job_id,
            applied,
        }))
    }
    pub fn commit_prepared_raster_native(
        &self,
        admission: Arc<NativeEditAdmission>,
        prepared: Arc<PreparedAnalysisRaster>,
        accepted_digest: String,
    ) -> Result<String, EngineError> {
        let p = prepared.take()?;
        self.with_native_edit(&admission, |s| {
            Ok(serde_json::to_string(
                &s.commit_prepared_raster(p, &accepted_digest)?,
            )?)
        })
    }
    pub fn export_prepared_raster(
        &self,
        result_id: String,
        expected_revision: u64,
        path: String,
        control: Arc<TerrainOperationControl>,
        idempotency_key: Option<String>,
    ) -> Result<String, EngineError> {
        let id = result_id.parse().map_err(fail)?;
        let outcome = self.with(|s| {
            s.begin_raster_delivery(
                id,
                expected_revision,
                path.into(),
                carto_session::JobRequest {
                    idempotency_key,
                    label: None,
                },
                control.control.clone(),
                false,
            )
        })?;
        json(match outcome {
            raster::BeginRasterDelivery::Previous(r) => r,
            raster::BeginRasterDelivery::New(job) => job.run()?,
        })
    }
}
