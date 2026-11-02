//! Read-only agent/native previews. Capture/finish hold the engine briefly;
//! SQL, terrain sampling and encoding own immutable input outside that lock.
use crate::{Engine, EngineError, SvgDocument, SvgOptions, ViewExtent};
use base64::Engine as _;
use carto_session::{InvokeRequest, InvokeTransport, PreparedInvocation};
use serde_json::{Value, json};

impl Engine {
    /// Only orchestration lives in FFI: shared Session owns all schema/policy,
    /// immutable work, resource/cancellation and exact-source outcome checks.
    pub(crate) fn complete_prepared_invocation(
        &self,
        prepared: PreparedInvocation,
    ) -> Result<InvokeTransport, EngineError> {
        let preview = match prepared {
            PreparedInvocation::Complete(outcome) => return Ok(outcome),
            PreparedInvocation::Analysis(work) => {
                let completed = match work.run() {
                    Ok(completed) => completed,
                    Err(outcome) => return Ok(outcome),
                };
                return self.with(|s| {
                    let previous = s.change_origin();
                    s.set_change_origin(completed.origin());
                    let outcome = completed.finish(s);
                    self.queue_events(s);
                    s.set_change_origin(previous);
                    Ok(outcome)
                });
            }
            PreparedInvocation::LabelPreview(work) => {
                let completed = match work.run() {
                    Ok(value) => value,
                    Err(error) => return Ok(error.into_outcome().into()),
                };
                let result = self.with(|s| Ok(s.finish_label_preview(completed)))?;
                return Ok(match result {
                    Ok(preview) => InvokeTransport::from(preview),
                    Err(error) => error.into_outcome().into(),
                });
            }
            PreparedInvocation::LabelOverlap(work) => {
                let completed = match work.run() {
                    Ok(value) => value,
                    Err(error) => return Ok(error.into_outcome().into()),
                };
                return self.with(|s| {
                    Ok(match s.finish_label_overlap(completed) {
                        Ok(report) => carto_session::Outcome::Success {
                            revision: s.revision(),
                            result: serde_json::to_value(report)?,
                            summary: "Measured label repair; a proposal_ready result awaits the user's Apply or Discard.".into(),
                        }
                        .into(),
                        Err(error) => error.into_outcome().into(),
                    })
                });
            }
            PreparedInvocation::DatabaseQuery(query) => {
                let completed = query.run();
                return self.with(|session| Ok(session.finish_database_query(completed)));
            }
            PreparedInvocation::Preview(preview) => preview,
            PreparedInvocation::ProposalBegin(work) => {
                let completed = match work.run() {
                    Ok(completed) => completed,
                    Err(error) => return Ok(error.into_outcome().into()),
                };
                return self.with(|s| {
                    Ok(match s.finish_proposal_begin(completed) {
                        Ok(record) => carto_session::Outcome::Success {
                            revision: s.revision(),
                            result: serde_json::to_value(record)?,
                            summary: "Proposal staged; not applied. The native card offers Before/After, Apply and Discard.".into(),
                        }.into(),
                        Err(error) => error.into_outcome().into(),
                    })
                });
            }
            PreparedInvocation::ProposalRetry(work) => {
                let completed = match work.run() {
                    Ok(completed) => completed,
                    Err(error) => return Ok(error.into_outcome().into()),
                };
                return self.with(|s| Ok(match s.finish_proposal_retry(completed) {
                    Ok(record) => carto_session::Outcome::Success {
                        revision: s.revision(), result: serde_json::to_value(record)?,
                        summary: "Current-base replacement staged and rendered; explicit native Apply is still required.".into(),
                    }.into(),
                    Err(error) => error.into_outcome().into(),
                }));
            }
            PreparedInvocation::ProposalPreview(work) => {
                let completed = match work.run() {
                    Ok(completed) => completed,
                    Err(error) => return Ok(error.into_outcome().into()),
                };
                return self.with(|s| Ok(s.finish_proposal_preview_invocation(completed)));
            }
            PreparedInvocation::Extent(invocation) => {
                let prepared = match invocation.prepare() {
                    Ok(value) => value,
                    Err(outcome) => return Ok(outcome),
                };
                return self.with(|s| Ok(s.finish_extent_invocation(prepared)));
            }
            PreparedInvocation::Output(mut invocation) => loop {
                let prepared = match invocation.prepare() {
                    Ok(value) => value,
                    Err(outcome) => return Ok(outcome),
                };
                match self.with(|s| Ok(s.finish_output_preparation(prepared)))? {
                    Ok(carto_session::OutputAdvance::Capture(next)) => invocation = next,
                    Ok(carto_session::OutputAdvance::Ready(worker)) => return Ok(worker.run()),
                    Err(outcome) => return Ok(outcome),
                }
            },
        };
        let prepared = match preview.prepare() {
            Ok(prepared) => prepared,
            Err(outcome) => return Ok(outcome),
        };
        let rendering =
            match self.with(|session| Ok(session.finish_preview_preparation(prepared)))? {
                Ok(rendering) => rendering,
                Err(outcome) => return Ok(outcome),
            };
        let completed = match rendering.render() {
            Ok(completed) => completed,
            Err(outcome) => return Ok(outcome),
        };
        self.with(|session| Ok(session.finish_preview_invocation(completed)))
    }
    fn map_preview_call(
        &self,
        operation: &str,
        args: Value,
    ) -> Result<InvokeTransport, EngineError> {
        let prepared = self
            .with(|session| Ok(session.prepare_invocation(InvokeRequest::new(operation, args))))?;
        self.complete_prepared_invocation(prepared)
    }
}
fn with_extent(args: &mut Value, extent: Option<ViewExtent>) {
    if let Some(extent) = extent {
        args["extent"] = json!({"min_x":extent.min_x,"min_y":extent.min_y,"max_x":extent.max_x,"max_y":extent.max_y});
    }
}
fn preview_string(outcome: &InvokeTransport) -> Result<&str, EngineError> {
    match outcome.outcome() {
        carto_session::Outcome::Success { result, .. } => result.as_str().ok_or_else(|| {
            EngineError::Failed("Preview returned an invalid transport payload".into())
        }),
        carto_session::Outcome::Failed { message } => Err(EngineError::Failed(message.clone())),
        carto_session::Outcome::Cancelled { .. } => {
            Err(EngineError::Failed("Preview was cancelled".into()))
        }
        carto_session::Outcome::StaleRevision { .. } => Err(EngineError::Failed(
            "The map changed while the preview was running; try again".into(),
        )),
        carto_session::Outcome::ValidationError { errors } => Err(EngineError::Failed(
            errors
                .iter()
                .map(|error| format!("{}: {}", error.path, error.message))
                .collect::<Vec<_>>()
                .join("; "),
        )),
        carto_session::Outcome::Unavailable { .. } => Err(EngineError::Failed(
            "The requested preview backend is unavailable in this build".into(),
        )),
        _ => Err(EngineError::Failed(
            "This document cannot produce the requested preview; reopen it and retry".into(),
        )),
    }
}
#[uniffi::export]
impl Engine {
    /// The exact bounded read-only render.png.render result, returned as native
    /// bytes. The native grant survives decoding and the final FFI handoff.
    pub fn render_map_png(
        &self,
        width: u32,
        height: u32,
        extent: Option<ViewExtent>,
    ) -> Result<Vec<u8>, EngineError> {
        let mut args = json!({"width":width,"height":height,"gpu":false});
        with_extent(&mut args, extent);
        let outcome = self.map_preview_call("render.png.render", args)?;
        base64::engine::general_purpose::STANDARD
            .decode(preview_string(&outcome)?)
            .map_err(|error| EngineError::Failed(error.to_string()))
    }
    /// Same closed self-contained SVG preview as the agent; no external files.
    pub fn render_map_svg(
        &self,
        width: u32,
        height: u32,
        options: SvgOptions,
    ) -> Result<SvgDocument, EngineError> {
        if options.link_prefix.is_some() {
            return Err(EngineError::Failed(
                "Read-only SVG embeds its images; use export for linked companions".into(),
            ));
        }
        let unit = match options.unit {
            crate::SvgUnit::Px => "px",
            crate::SvgUnit::Pt => "pt",
            crate::SvgUnit::Mm => "mm",
        };
        let mut args = json!({"width":width,"height":height,"options":{"precision":options.precision,"unit":unit,"illustrator":options.illustrator,"outline_text":options.outline_text}});
        with_extent(&mut args, options.extent);
        let outcome = self.map_preview_call("render.svg.render", args)?;
        Ok(SvgDocument {
            svg: preview_string(&outcome)?.to_string(),
            linked_images: Vec::new(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SvgUnit;
    use serde_json::{Value, json};
    #[test]
    fn native_preview_wrappers_match_invoke_and_preserve_document_history() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("square.geojson");
        std::fs::write(&source,r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{},"geometry":{"type":"Polygon","coordinates":[[[0,0],[1,0],[1,1],[0,1],[0,0]]]}}]}"#).unwrap();
        let engine = Engine::new();
        engine
            .import_vector(source.to_string_lossy().into_owned(), None)
            .unwrap();
        let extent = ViewExtent {
            min_x: -0.25,
            min_y: -0.5,
            max_x: 1.25,
            max_y: 1.5,
        };
        let before = engine.project_json().unwrap();
        let undo = engine
            .with(|s| {
                Ok((
                    s.revision(),
                    s.undo_label().map(str::to_owned),
                    s.jobs().list(),
                ))
            })
            .unwrap();
        let direct = engine.render_map_png(48, 32, Some(extent)).unwrap();
        let args = json!({"width":48,"height":32,"gpu":false,"extent":{"min_x":extent.min_x,"min_y":extent.min_y,"max_x":extent.max_x,"max_y":extent.max_y}});
        let wire: Value = serde_json::from_str(
            &engine
                .invoke("render.png.render".into(), args.to_string(), None, None)
                .unwrap(),
        )
        .unwrap();
        assert_eq!(wire["outcome"], "success");
        assert_eq!(
            base64::engine::general_purpose::STANDARD
                .decode(wire["result"].as_str().unwrap())
                .unwrap(),
            direct
        );
        for unit in [SvgUnit::Px, SvgUnit::Pt, SvgUnit::Mm] {
            let name = match unit {
                SvgUnit::Px => "px",
                SvgUnit::Pt => "pt",
                SvgUnit::Mm => "mm",
            };
            let direct = engine
                .render_map_svg(
                    48,
                    32,
                    SvgOptions {
                        precision: 3,
                        unit,
                        illustrator: true,
                        link_prefix: None,
                        outline_text: true,
                        extent: Some(extent),
                    },
                )
                .unwrap();
            let mut svg_args = args.clone();
            svg_args.as_object_mut().unwrap().remove("gpu");
            svg_args["options"] =
                json!({"precision":3,"unit":name,"illustrator":true,"outline_text":true});
            let wire: Value = serde_json::from_str(
                &engine
                    .invoke("render.svg.render".into(), svg_args.to_string(), None, None)
                    .unwrap(),
            )
            .unwrap();
            assert_eq!(wire["outcome"], "success");
            assert_eq!(wire["result"], direct.svg);
            assert!(direct.linked_images.is_empty());
        }
        assert_eq!(engine.project_json().unwrap(), before);
        assert_eq!(
            engine
                .with(|s| Ok((
                    s.revision(),
                    s.undo_label().map(str::to_owned),
                    s.jobs().list()
                )))
                .unwrap(),
            undo
        );
        assert!(engine.render_map_png(1025, 8, None).is_err());
        assert!(
            engine
                .render_map_svg(
                    8,
                    8,
                    SvgOptions {
                        precision: 2,
                        unit: SvgUnit::Px,
                        illustrator: false,
                        link_prefix: Some("file-".into()),
                        outline_text: false,
                        extent: None
                    }
                )
                .is_err()
        );
        assert_eq!(engine.project_json().unwrap(), before);
    }
}

#[cfg(test)]
mod output_tests {
    use super::*;
    use std::sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    };
    struct HeldProgress {
        first: AtomicBool,
        reached: Mutex<mpsc::Sender<()>>,
        resume: Mutex<mpsc::Receiver<()>>,
    }
    impl crate::JobObserver for HeldProgress {
        fn job_changed(&self, event: crate::JobEvent) {
            if event
                .job
                .progress
                .as_ref()
                .is_some_and(|p| p.done > 0 && ["strips", "rows"].contains(&p.stage.as_str()))
                && !self.first.swap(true, Ordering::AcqRel)
            {
                self.reached.lock().unwrap().send(()).unwrap();
                self.resume
                    .lock()
                    .unwrap()
                    .recv_timeout(std::time::Duration::from_secs(10))
                    .expect("test releases actual progress callback");
            }
        }
    }
    #[test]
    fn controlled_output_releases_engine_lock_during_real_progress_and_stop_preserves_files() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source.geojson");
        std::fs::write(&source,r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{},"geometry":{"type":"Point","coordinates":[0,0]}}]}"#).unwrap();
        let engine = Engine::new();
        engine
            .import_vector(source.to_string_lossy().into_owned(), None)
            .unwrap();
        let path = dir.path().join("map.png");
        std::fs::write(&path, b"prior output").unwrap();
        let before = engine.project_json().unwrap();
        let revision = engine.revision();
        let control = engine.begin_agent_run(engine.document_id()).unwrap();
        let arguments =
            json!({"path":path,"format":"png","width":64,"height":768,"world_file":true});
        let staged: Value = serde_json::from_str(
            &engine
                .invoke_agent_controlled(
                    control.clone(),
                    "export.raster.run".into(),
                    arguments.to_string(),
                    Some(revision),
                    Some("real-native-output".into()),
                )
                .unwrap(),
        )
        .unwrap();
        assert_eq!(staged["outcome"], "needs_approval");
        let approval = staged["approval_id"].as_str().unwrap().to_owned();
        engine
            .grant_agent_approval(control.clone(), approval.clone())
            .unwrap();
        let (reached_tx, reached_rx) = mpsc::channel();
        let (resume_tx, resume_rx) = mpsc::channel();
        engine.set_job_observer(Some(Arc::new(HeldProgress {
            first: AtomicBool::new(false),
            reached: Mutex::new(reached_tx),
            resume: Mutex::new(resume_rx),
        })));
        let worker = {
            let engine = engine.clone();
            let control = control.clone();
            std::thread::spawn(move || {
                engine.invoke_agent_request_controlled(control,json!({"operation_id":"export.raster.run","arguments":arguments,"expected_revision":revision,"idempotency_key":"real-native-output","approval_id":approval}).to_string()).unwrap()
            })
        };
        reached_rx
            .recv_timeout(std::time::Duration::from_secs(10))
            .expect("real output emits first strip progress");
        let (read_tx, read_rx) = mpsc::channel();
        let reader = {
            let engine = engine.clone();
            std::thread::spawn(move || read_tx.send(engine.project_json().unwrap()).unwrap())
        };
        let read = read_rx.recv_timeout(std::time::Duration::from_secs(3));
        control.stop();
        resume_tx.send(()).unwrap();
        let actual: Value = serde_json::from_str(&worker.join().unwrap()).unwrap();
        reader.join().unwrap();
        assert_eq!(
            read.expect("live engine lock is free while output callback is held"),
            before
        );
        assert_eq!(actual["outcome"], "cancelled");
        assert_eq!(std::fs::read(&path).unwrap(), b"prior output");
        assert!(!path.with_extension("pgw").exists());
        assert!(!path.with_extension("prj").exists());
        assert_eq!(engine.project_json().unwrap(), before);
        assert_eq!(engine.revision(), revision);
        assert_eq!(
            engine.job_list().last().unwrap().state,
            crate::JobState::Cancelled
        );
    }
}
