//! A detached geometry inspection retains the owning document revision.
//! Clients must discard the row-id selection on any change or document close.
use super::*;

pub struct GeometryCapture {
    request: GeometryCheckRequest,
    source: Layer,
    document_id: carto_core::DocumentId,
    revision: u64,
    db: Database,
    job: JobHandle,
    cancel: Arc<AtomicBool>,
}

impl Session {
    pub fn capture_geometry(
        &self,
        request: GeometryCheckRequest,
        cancel: Arc<AtomicBool>,
    ) -> Result<GeometryCapture, SessionError> {
        check_cancel(&cancel)?;
        validate_key(&request.key_column, false).map_err(invalid)?;
        let source = source_layer(&self.project, request.source)?.clone();
        self.check_unlocked(source.id)?;
        let db = self
            .database()
            .ok_or(SessionError::NoDatabase)?
            .try_clone()?;
        let stop = cancel.clone();
        let spec = JobSpec::import("data.geometry.check", JobRequest::default())
            .labelled("Check vector geometry")
            .for_layer(source.id)
            .run_inline()
            .on_cancel(move || stop.store(true, Ordering::Release));
        let JobTicket::New(job) = self.register_job_with_read_cancellation(spec, &cancel)? else {
            return Err(invalid("The geometry check could not be registered"));
        };
        Ok(GeometryCapture {
            request,
            source,
            document_id: self.document_id(),
            revision: self.revision(),
            db,
            job,
            cancel,
        })
    }

    pub fn geometry_check(
        &self,
        request: GeometryCheckRequest,
    ) -> Result<GeometryCheckReport, SessionError> {
        self.geometry_check_with_cancel(request, Arc::default())
    }

    pub fn geometry_check_with_cancel(
        &self,
        request: GeometryCheckRequest,
        cancel: Arc<AtomicBool>,
    ) -> Result<GeometryCheckReport, SessionError> {
        self.capture_geometry(request, cancel)?.run()
    }
}

impl GeometryCapture {
    pub fn run(self) -> Result<GeometryCheckReport, SessionError> {
        let Self {
            request,
            source,
            document_id,
            revision,
            db,
            job,
            cancel,
        } = self;
        let result = (|| {
            job.start_unless_cancelled(&|| cancel.load(Ordering::Acquire))?;
            check_cancel(&cancel)?;
            let control =
                TerrainReadControl::with_cancellation(MAX_DERIVED_BYTES, Arc::clone(&cancel))?;
            job.progress("Checking keys and topology", 0, Some(1));
            let input = extract_input(&source, &request.key_column)?;
            let (snapshot, findings) =
                input.check_geometry(db, request.coverage_tolerance, &control)?;
            let snapshot = receipt::source_snapshot(&source, &snapshot)?;
            let crs = source_crs(&source)?;
            job.progress("Checked geometry", 1, Some(1));
            Ok(GeometryCheckReport {
                request,
                document_id,
                revision,
                snapshot,
                crs,
                findings,
            })
        })();
        job.finish(check_cancel(&cancel).and(result), vec![], None)
    }
}
