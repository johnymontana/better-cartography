//! Opt-in #320 measurement tool over public production APIs, never run by tests.
//! See scripts/terrain-qualification/CANCELLATION.md. No GUI or source mutation.
use carto_core::{Crs, terrain::*};
use carto_session::{
    ExportSize, RasterFormat, Session, SessionError,
    map_export::{ExportCommitState, MapExportControl, MapExportFormat, MapExportOptions},
    terrain::TerrainImportSpec,
};
use carto_terrain::{
    BudgetedTerrainTile, ElevationProvider, TerrainMemoryBudget, TerrainReadControl,
    TerrainReadError,
    executor::{
        ActualBackend, Backend, CompiledTerrainPlan, TerrainExecutor,
        scheduler::{PreviewChannel, TerrainScheduler},
    },
    process_terrain_budget,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    error::Error,
    fs,
    io::Read,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

type Result<T> = std::result::Result<T, Box<dyn Error>>;
const GATE_NS: u64 = 1_000_000_000;
const MAX_WINDOWS: usize = 64;
const START_WAIT: Duration = Duration::from_secs(30);
fn ns(duration: Duration) -> u64 {
    u64::try_from(duration.as_nanos()).unwrap_or(u64::MAX)
}
fn sha(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn terminal(error: &TerrainReadError) -> Value {
    json!({"cancelled": matches!(error, TerrainReadError::Cancelled), "error": error.to_string()})
}
fn verdict(exercised: bool, invariant: bool, bound: u64) -> &'static str {
    if !invariant {
        "FAIL"
    } else if !exercised {
        "NOT_EXERCISED"
    } else if bound <= GATE_NS {
        "PASS"
    } else {
        "FAIL"
    }
}
fn ledger(budget: &TerrainMemoryBudget) -> Value {
    json!({"limit_bytes": budget.limit(), "live_bytes": budget.used_bytes(),
        "high_water_bytes": budget.peak_bytes(), "scope": "application admission; not process RSS"})
}
fn scheduler(budget: &TerrainMemoryBudget) -> carto_terrain::executor::Result<TerrainScheduler> {
    TerrainScheduler::with_budget(Backend::Cpu, budget.clone(), 4, 0)
}
fn queued() -> Result<Value> {
    let budget = process_terrain_budget()?;
    let scheduler = scheduler(&budget)?;
    let (start_tx, start) = mpsc::sync_channel(1);
    let (release, gate) = mpsc::sync_channel(1);
    let blocker = scheduler.submit_export_task(move |_, _| {
        let _ = start_tx.send(());
        gate.recv_timeout(START_WAIT)
            .map_err(|e| TerrainReadError::Io(e.to_string()))?;
        Ok(())
    })?;
    start.recv_timeout(START_WAIT)?;
    let entered = Arc::new(AtomicUsize::new(0));
    let count = entered.clone();
    let channel = PreviewChannel::unique()?;
    let task = scheduler.submit_preview_task(channel, 1, move |_, _| {
        count.fetch_add(1, Ordering::SeqCst);
        Ok(())
    })?;
    let before = scheduler.state()?;
    let cancelled = Instant::now();
    task.cancel();
    let cancel_return_ns = ns(cancelled.elapsed());
    release.send(())?;
    let result = task.wait();
    let returned_ns = ns(cancelled.elapsed());
    let mut published = false;
    let result = match result {
        Ok(delivery) => {
            json!({"cancelled": false, "publication_error": delivery.publish(|_| {published = true;}).err().map(|e|e.to_string())})
        }
        Err(error) => terminal(&error),
    };
    blocker.wait()?.publish(|_| ())?;
    scheduler.release_channel(channel)?;
    let invariant =
        entered.load(Ordering::SeqCst) == 0 && !published && result["cancelled"] == true;
    Ok(
        json!({"status": verdict(before.active && before.queued == 1, invariant, returned_ns),
        "phase_evidence": "sole worker blocked; target admitted in its queue before cancel", "executed_target": entered.load(Ordering::SeqCst),
        "cancel_return_ns": cancel_return_ns, "owned_terminal_upper_ns": returned_ns,
        "publication_accepted": published, "terminal": result, "ledger": ledger(&budget),
        "limit": "scheduler metadata still live here; no zero-live or running arithmetic claim"}),
    )
}
fn delivered() -> Result<Value> {
    let budget = process_terrain_budget()?;
    let scheduler = scheduler(&budget)?;
    let channel = PreviewChannel::unique()?;
    let delivery = scheduler
        .submit_preview_task(channel, 1, |_, _| Ok(7u32))?
        .wait()?;
    let cancelled = Instant::now();
    scheduler.invalidate(channel)?;
    let cancel_return_ns = ns(cancelled.elapsed());
    let mut published = false;
    let result = delivery.publish(|_| {
        published = true;
    });
    let returned_ns = ns(cancelled.elapsed());
    let refused = matches!(result, Err(TerrainReadError::Cancelled));
    scheduler.release_channel(channel)?;
    Ok(
        json!({"status": verdict(true, refused && !published, returned_ns),
        "phase_evidence": "actual delivery obtained before exact-channel invalidation",
        "cancel_return_ns": cancel_return_ns, "publication_refusal_upper_ns": returned_ns,
        "publication_accepted": published, "ledger": ledger(&budget),
        "limit": "publication barrier only; worker had already completed"}),
    )
}
struct Plane {
    grid: ProcessingGrid,
}
impl Plane {
    fn new() -> Self {
        Self {
            grid: ProcessingGrid {
                crs: Crs::Epsg { code: 2056 },
                origin: [2_600_000., 1_200_000.],
                resolution_m: 30.,
                width: 2048,
                height: 2048,
            },
        }
    }
}
fn allocated<T: Clone>(n: usize, value: T) -> carto_terrain::executor::Result<Vec<T>> {
    let mut output = Vec::new();
    output
        .try_reserve_exact(n)
        .map_err(|e| TerrainReadError::AllocationFailed(e.to_string()))?;
    output.resize(n, value);
    Ok(output)
}
impl ElevationProvider for Plane {
    fn grid(&self) -> &ProcessingGrid {
        &self.grid
    }
    fn read(
        &mut self,
        w: GridWindow,
        c: &TerrainReadControl,
    ) -> carto_terrain::executor::Result<BudgetedTerrainTile> {
        c.check_cancelled()?;
        let n = w
            .checked_cells()
            .ok_or_else(|| TerrainReadError::InvalidConfiguration("window overflow".into()))?;
        let memory = c.reserve_bytes(n as u64 * 6)?;
        let mut values = allocated(n, 0.0f32)?;
        let mut valid = allocated(n, false)?;
        let filled = allocated(n, false)?;
        for row in 0..w.height {
            c.check_cancelled()?;
            for column in 0..w.width {
                let x = w.x + i64::from(column);
                let y = w.y + i64::from(row);
                let i = row as usize * w.width as usize + column as usize;
                if x >= 0 && y >= 0 && (x as u64) < self.grid.width && (y as u64) < self.grid.height
                {
                    // Exact binary plane, no I/O, separate from the real-map latency workload.
                    values[i] = 500. + x as f32 / 8. - y as f32 / 16.;
                    valid[i] = true;
                }
            }
        }
        BudgetedTerrainTile::new(
            TerrainTile {
                window: w,
                values: TerrainValues::Elevation(values),
                valid,
                filled,
            },
            memory,
        )
    }
}
fn plan(provider: &Plane, cpu: bool) -> Result<(CompiledTerrainPlan, String)> {
    let mut graph: TerrainPipeline = serde_json::from_str(include_str!(
        "../../../../scripts/terrain-qualification/workloads/alps-mattertal-classic.json"
    ))?;
    if cpu {
        let id = TerrainNodeId("00000000-0000-4000-8000-000000000003".parse()?);
        graph.nodes.insert(
            0,
            TerrainNode {
                id,
                enabled: true,
                bypass: None,
                operation: TerrainOperation::GaussianV1 {
                    elevation: TerrainInput::OriginalElevation,
                    sigma_m: 60.,
                    truncate_sigma: 3.,
                },
            },
        );
        if let TerrainOperation::Classic { elevation, .. } = &mut graph.nodes[1].operation {
            *elevation = TerrainInput::Node { id };
        }
    }
    let hash = sha(&serde_json::to_vec(&graph)?);
    Ok((
        CompiledTerrainPlan::procedural(
            &graph,
            &provider.grid,
            TerrainQuality::Final,
            "qualification-cancel-plane-v1",
        )?,
        hash,
    ))
}
fn cpu() -> Result<Value> {
    let budget = process_terrain_budget()?;
    let scheduler = scheduler(&budget)?;
    let mut provider = Plane::new();
    let (plan, graph_sha256) = plan(&provider, true)?;
    let completed = Arc::new(AtomicUsize::new(0));
    let count = completed.clone();
    let nodes = Arc::new(AtomicUsize::new(0));
    let node_count = nodes.clone();
    let (started_tx, started) = mpsc::sync_channel(1);
    let channel = PreviewChannel::unique()?;
    // Record the closure outcome before the scheduler can replace an already
    // completed result with its cancellation/publication barrier.
    let actual_terminal = Arc::new(AtomicUsize::new(0));
    let worker_terminal = actual_terminal.clone();
    let task = scheduler.submit_preview_task(channel, 1, move |executor, control| {
        let result = (|| -> carto_terrain::executor::Result<()> {
            for index in 0..MAX_WINDOWS {
                control.check_cancelled()?;
                let w = GridWindow {
                    x: (index % 8 * 256) as i64,
                    y: (index / 8 * 256) as i64,
                    width: 256,
                    height: 256,
                };
                let output = executor.execute_window(&plan, &mut provider, w, control)?;
                node_count.fetch_add(
                    output
                        .stats
                        .nodes
                        .iter()
                        .filter(|n| n.backend == ActualBackend::Cpu)
                        .count(),
                    Ordering::SeqCst,
                );
                drop(output);
                count.fetch_add(1, Ordering::SeqCst);
                if index == 0 {
                    let _ = started_tx.send(());
                }
            }
            Ok(())
        })();
        worker_terminal.store(
            match &result {
                Ok(()) => 1,
                Err(TerrainReadError::Cancelled) => 2,
                Err(_) => 3,
            },
            Ordering::SeqCst,
        );
        result
    })?;
    // Failure before a completed numeric window is NOT a running-case pass.
    let reached = started.recv_timeout(START_WAIT).is_ok();
    let completed_at_cancel = completed.load(Ordering::SeqCst);
    let cancelled = Instant::now();
    task.cancel();
    let cancel_return_ns = ns(cancelled.elapsed());
    let result = task.wait();
    let returned_ns = ns(cancelled.elapsed());
    let mut published = false;
    let result = match result {
        Ok(delivery) => {
            json!({"cancelled": false, "publication_error": delivery.publish(|_| {published = true;}).err().map(|e|e.to_string())})
        }
        Err(error) => terminal(&error),
    };
    let completed_at_return = completed.load(Ordering::SeqCst);
    scheduler.release_channel(channel)?;
    let actual_terminal = actual_terminal.load(Ordering::SeqCst);
    let exercised = reached
        && completed_at_cancel > 0
        && completed_at_return < MAX_WINDOWS
        && actual_terminal == 2;
    let invariant = !published && result["cancelled"] == true && matches!(actual_terminal, 1 | 2);
    Ok(
        json!({"status": verdict(exercised, invariant, returned_ns), "graph_sha256": graph_sha256,
        "completed_at_cancel": completed_at_cancel, "completed_at_return": completed_at_return, "max_windows": MAX_WINDOWS,
        "actual_cpu_nodes": nodes.load(Ordering::SeqCst), "cancel_return_ns": cancel_return_ns,
        "closure_terminal_before_scheduler": match actual_terminal { 1=>"completed",2=>"cancelled",3=>"other_error",_=>"missing" },
        "owned_terminal_upper_ns": returned_ns, "publication_accepted": published, "terminal": result,
        "ledger": ledger(&budget), "blocking_io": "none: in-memory provider",
        "limit": "running aggregate after first completed numeric window; not instruction-level preemption; scheduler metadata still live"}),
    )
}
fn metal() -> Result<Value> {
    let budget = process_terrain_budget()?;
    let control = budget.control();
    let mut provider = Plane::new();
    let (plan, graph_sha256) = plan(&provider, false)?;
    let mut executor = TerrainExecutor::new(Backend::RequireMetal, 0);
    if !executor.metal_available() {
        return Ok(
            json!({"status":"NOT_EXERCISED", "reason":"no actual Metal device", "graph_sha256":graph_sha256}),
        );
    }
    executor.inject_gpu_cancellation_after_submit(true);
    let entered = Instant::now();
    let result = executor.execute_window(
        &plan,
        &mut provider,
        GridWindow {
            x: 256,
            y: 256,
            width: 256,
            height: 256,
        },
        &control,
    );
    let whole_call_ns = ns(entered.elapsed());
    // This fresh control has no external canceller. Its cancellation bit can
    // only be set by the existing hook immediately after actual command.commit().
    let injected = matches!(control.check_cancelled(), Err(TerrainReadError::Cancelled));
    let cancelled = matches!(result, Err(TerrainReadError::Cancelled));
    let error = result.as_ref().err().map(ToString::to_string);
    drop(result);
    executor.clear_cache();
    drop(executor);
    Ok(
        json!({"status":verdict(injected, cancelled && control.used_bytes()==0, whole_call_ns),
        "graph_sha256":graph_sha256,"actual_submit_hook_reached":injected,"terminal_cancelled":cancelled,"error":error,
        "whole_execute_call_upper_ns":whole_call_ns,"publication_accepted":false,"ledger":ledger(&budget),
        "limit":"existing hook cancels only after real command commit; waitUntilCompleted precedes return; whole-call time conservatively includes pre-cancel work; no exact cancel timestamp or native click claim"}),
    )
}
fn model(session: &Session) -> Result<Value> {
    Ok(
        json!({"project_sha256":sha(session.project_json()?.as_bytes()),"undo":session.undo_label(),"redo":session.redo_label()}),
    )
}
fn export(package: &Path, out: &Path) -> Result<Value> {
    let session = Session::open_package(package)?;
    if !session.has_terrain_layers() {
        return Err("requires actual terrain package".into());
    }
    let before = model(&session)?;
    let directory = out.join("targets");
    fs::create_dir(&directory)?;
    let path = directory.join("existing.png");
    let targets = [
        path.clone(),
        path.with_extension("pgw"),
        path.with_extension("prj"),
    ];
    for path in &targets {
        fs::write(path, b"previous complete output")?;
    }
    let options = MapExportOptions {
        size: ExportSize::Pixels {
            width: 512,
            height: 512,
            dpi: 72.,
        },
        extent: None,
        format: MapExportFormat::Raster {
            format: RasterFormat::Png,
            bits: 8,
            background: None,
            world_file: true,
        },
        terrain_layer: None,
    };
    let control = MapExportControl::new()?;
    control.enable_timings()?;
    let baseline = control.terrain().used_bytes();
    let job =
        session.finish_map_export(session.capture_map_export(options, &control)?.prepare()?)?;
    let mut cancel_start = None;
    let mut cancel_return_ns = None;
    let mut progress_seen = None;
    let result = job.run(&path, &mut |progress| {
        progress_seen = Some((progress.done_rows, progress.total_rows));
        let start = Instant::now();
        control.cancel();
        cancel_return_ns = Some(ns(start.elapsed()));
        cancel_start = Some(start);
        false
    });
    let returned_ns = cancel_start.map(|t| ns(t.elapsed()));
    let timing = control.timings();
    let preserved = targets
        .iter()
        .all(|path| fs::read(path).is_ok_and(|b| b == b"previous complete output"));
    let file_count = fs::read_dir(&directory)?.count();
    let unchanged = model(&session)? == before;
    let exercised = progress_seen.is_some_and(|(done, total)| done == 1 && done < total)
        && timing
            .as_ref()
            .is_some_and(|t| t.completed_strips == 1 && t.cpu_nodes + t.metal_nodes > 0);
    let invariant = result.cancelled
        && result.publication.state == ExportCommitState::Uncommitted
        && preserved
        && file_count == 3
        && unchanged
        && control.terrain().used_bytes() == baseline;
    let status = verdict(exercised, invariant, returned_ns.unwrap_or(u64::MAX));
    let retry = MapExportControl::new()?;
    let retry_job =
        session.finish_map_export(session.capture_map_export(options, &retry)?.prepare()?)?;
    let retry_result = retry_job.run(&out.join("retry.png"), &mut |_| true);
    let retry_committed = retry_result.publication.state == ExportCommitState::Committed;
    let final_model_unchanged = model(&session)? == before;
    Ok(
        json!({"status":if retry_committed && final_model_unchanged {status}else{"FAIL"},"cancel_return_ns":cancel_return_ns,
        "owned_run_return_upper_ns":returned_ns,"progress":progress_seen,"cancelled":result.cancelled,
        "publication":format!("{:?}", result.publication.state),"prior_three_files_unchanged":preserved,"target_file_count":file_count,
        "model_history_unchanged":unchanged&&final_model_unchanged,"retained_control_live_baseline":baseline,
        "live_after_cancel":control.terrain().used_bytes(),"timings":timing,"retry_committed":retry_committed,
        "limit":"cancel after first actual encoded strip; bound includes remaining cleanup/I/O, no subtraction or inside-I/O claim"}),
    )
}
fn import(spec_path: &Path) -> Result<Value> {
    if fs::metadata(spec_path)?.len() > 1 << 20 {
        return Err("import spec exceeds 1MiB".into());
    }
    let bytes = fs::read(spec_path)?;
    let spec: TerrainImportSpec = serde_json::from_slice(&bytes)?;
    if spec.sources.is_empty()
        || spec
            .sources
            .iter()
            .any(|s| !matches!(&s.location, TerrainLocation::LinkedFile { .. }))
    {
        return Err("import cohort accepts pinned local linked inputs only".into());
    }
    let mut session = Session::new("cancellation receipt");
    let before = model(&session)?;
    // Match current native import's own 128MiB allowance; it is not the process
    // shared preview/export ledger. This cohort has no simultaneous job.
    let control = TerrainReadControl::new(128 << 20)?;
    let snapshot = session.snapshot_terrain_import(spec.clone(), control.clone())?;
    let (start_tx, start) = mpsc::sync_channel(1);
    let worker = std::thread::spawn(move || {
        let _ = start_tx.send(());
        snapshot.prepare()
    });
    start.recv_timeout(START_WAIT)?;
    let cancel = Instant::now();
    control.cancel();
    let cancel_return_ns = ns(cancel.elapsed());
    let prepared = worker.join().map_err(|_| "import worker panicked")?;
    let returned_ns = ns(cancel.elapsed());
    let mut prepared_before_or_during_cancel = false;
    let refused = match prepared {
        Ok(value) => {
            prepared_before_or_during_cancel = true;
            session.commit_terrain_import(value, "must refuse").is_err()
        }
        Err(SessionError::Cancelled | SessionError::Terrain(TerrainReadError::Cancelled)) => true,
        Err(e) => return Err(e.into()),
    };
    let unchanged = model(&session)? == before;
    let live_after = control.used_bytes();
    let retry_control = TerrainReadControl::new(128 << 20)?;
    let retry = session
        .snapshot_terrain_import(spec, retry_control.clone())?
        .prepare()?;
    session.commit_terrain_import(retry, "retry")?;
    session.undo()?;
    let retry_restored = session.project_json().map(|s| sha(s.as_bytes()))?
        == before["project_sha256"].as_str().unwrap_or("");
    Ok(
        json!({"status":if refused&&unchanged&&live_after==0&&retry_restored {"NOT_EXERCISED"}else{"FAIL"},
        "spec_sha256":sha(&bytes),"worker_entry_observed":true,"native_acquisition_phase_observed":false,
        "cancel_return_ns":cancel_return_ns,"owned_worker_return_upper_ns":returned_ns,
        "worker_return_bound_status":verdict(true,refused,returned_ns),"publication_refused":refused,
        "prepared_before_or_during_cancel":prepared_before_or_during_cancel,"model_history_unchanged":unchanged,
        "live_after_cancel":live_after,"limit_bytes":control.max_bytes(),"peak_bytes":control.peak_bytes(),
        "retry_commit_undo_project_exact":retry_restored,
        "limit":"public prepare has no acquisition progress seam: entry/owned return prove a barrier bound, not running native import or a blocking-I/O phase. Overall remains NOT_EXERCISED; native evidence is required."}),
    )
}
// Supplemental controlled observation only. The ordinary import cohort above
// deliberately remains NOT_EXERCISED. No worker gate or artificial delay exists:
// the operator samples the named freely running worker, then atomically publishes
// a small command. The command is NOT trusted as evidence of acquisition entry.
fn import_observed(spec_path: &Path, out: &Path) -> Result<Value> {
    if fs::metadata(spec_path)?.len() > 1 << 20 {
        return Err("import spec exceeds 1MiB".into());
    }
    let bytes = fs::read(spec_path)?;
    let spec: TerrainImportSpec = serde_json::from_slice(&bytes)?;
    if spec.sources.is_empty()
        || spec.sources.len() > 64
        || spec.sources.iter().any(|s| {
            !matches!(&s.location, TerrainLocation::LinkedFile { .. })
                || !matches!(&s.expected_revision, Some(SourceRevision::Sha256 { .. }))
        })
    {
        return Err("observed import accepts 1..=64 SHA-pinned local inputs only".into());
    }
    let mut session = Session::new("observed cancellation receipt");
    let before = model(&session)?;
    let control = TerrainReadControl::new(128 << 20)?;
    let snapshot = session.snapshot_terrain_import(spec.clone(), control.clone())?;
    let command = format!("{}\n{}\n", std::process::id(), sha(&bytes));
    let command_path = out.join("cancel-command.txt");
    // Written before worker launch, so finding this file alone proves no phase.
    fs::write(
        out.join("import-observation.json"),
        serde_json::to_vec_pretty(&json!({
            "pid": std::process::id(), "worker_name": "qualification-import",
            "spec_sha256": sha(&bytes), "command_path": command_path,
            "command_contents": command, "command_wait_seconds": START_WAIT.as_secs(),
            "phase_evidence": "external stack sample required; this metadata is not acquisition evidence"
        }))?,
    )?;
    let worker = std::thread::Builder::new()
        .name("qualification-import".into())
        .spawn(move || snapshot.prepare())?;
    let waiting = Instant::now();
    let mut command_received = false;
    let mut command_error = None;
    while !worker.is_finished() && waiting.elapsed() < START_WAIT {
        match fs::File::open(&command_path) {
            Ok(file) => {
                let mut contents = String::new();
                match file.take(129).read_to_string(&mut contents) {
                    Ok(_) if contents == command => command_received = true,
                    Ok(_) => {
                        command_error = Some("invalid or oversized cancellation command".into())
                    }
                    Err(error) => command_error = Some(error.to_string()),
                }
                break;
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                command_error = Some(error.to_string());
                break;
            }
        }
        // Poll only the operator command. The import worker is never paused.
        std::thread::sleep(Duration::from_millis(5));
    }
    let finished_before_cancel = worker.is_finished();
    let cancel = Instant::now();
    control.cancel();
    let cancel_return_ns = ns(cancel.elapsed());
    let prepared = worker
        .join()
        .map_err(|_| "observed import worker panicked")?;
    let returned_ns = ns(cancel.elapsed());
    // Keep all receipt work, retry and hashing outside this conservative bound.
    let (closure_cancelled, prepared_before_or_during_cancel, refused, worker_error) =
        match prepared {
            Ok(value) => (
                false,
                true,
                session.commit_terrain_import(value, "must refuse").is_err(),
                None,
            ),
            Err(SessionError::Cancelled | SessionError::Terrain(TerrainReadError::Cancelled)) => {
                (true, false, true, None)
            }
            Err(error) => (false, false, false, Some(error.to_string())),
        };
    let unchanged = model(&session)? == before;
    let live_after = control.used_bytes();
    // Preserve cancellation evidence even if the separate fresh retry times out.
    fs::write(
        out.join("cancellation-return.json"),
        serde_json::to_vec_pretty(&json!({
            "case": "import-observed", "pid": std::process::id(), "spec_sha256": sha(&bytes),
            "status": "INCOMPLETE_RETRY_AND_PHASE_REVIEW_PENDING",
            "command_received": command_received, "command_error": command_error,
            "finished_before_cancel": finished_before_cancel, "closure_cancelled": closure_cancelled,
            "worker_error": worker_error, "cancel_return_ns": cancel_return_ns,
            "owned_worker_return_upper_ns": returned_ns, "publication_refused": refused,
            "model_history_unchanged": unchanged, "live_after_cancel": live_after
        }))?,
    )?;
    let retry_result = (|| -> Result<bool> {
        let retry_control = TerrainReadControl::new(128 << 20)?;
        let retry = session
            .snapshot_terrain_import(spec, retry_control)?
            .prepare()?;
        session.commit_terrain_import(retry, "retry")?;
        session.undo()?;
        Ok(session.project_json().map(|s| sha(s.as_bytes()))?
            == before["project_sha256"].as_str().unwrap_or(""))
    })();
    let retry_restored = matches!(&retry_result, Ok(true));
    let retry_error = retry_result.err().map(|error| error.to_string());
    let invariant = refused
        && unchanged
        && live_after == 0
        && retry_restored
        && command_error.is_none()
        && worker_error.is_none();
    let exercised = command_received && !finished_before_cancel && closure_cancelled;
    let bound_status = verdict(exercised, invariant, returned_ns);
    Ok(json!({
        "status": if bound_status == "FAIL" { "FAIL" } else { "NOT_EXERCISED" },
        "supplemental": true, "spec_sha256": sha(&bytes), "command_received": command_received,
        "command_error": command_error, "finished_before_cancel": finished_before_cancel,
        "closure_cancelled": closure_cancelled, "worker_error": worker_error,
        "native_acquisition_phase_observed": false,
        "phase_evidence_status": "EXTERNAL_STACK_REVIEW_REQUIRED",
        "cancel_return_ns": cancel_return_ns, "owned_worker_return_upper_ns": returned_ns,
        "owned_worker_return_bound_status": bound_status, "publication_refused": refused,
        "prepared_before_or_during_cancel": prepared_before_or_during_cancel,
        "model_history_unchanged": unchanged, "live_after_cancel": live_after,
        "limit_bytes": control.max_bytes(), "peak_bytes": control.peak_bytes(),
        "retry_commit_undo_project_exact": retry_restored, "retry_error": retry_error,
        "limit": "A signal does not prove acquisition. Independently review the retained sample for this PID/named worker/spec and link it to this bound; preserve original import rows. Bound includes cleanup and any blocking I/O without subtraction."
    }))
}
fn execute(case: &str, input: Option<&Path>, out: &Path) -> Result<Value> {
    match case {
        "queued" => queued(),
        "delivered" => delivered(),
        "cpu" => cpu(),
        "metal" => metal(),
        "export" => export(input.ok_or("export needs a package path")?, out),
        "import" => import(input.ok_or("import needs its preparation spec JSON")?),
        "import-observed" => import_observed(
            input.ok_or("import-observed needs a SHA-pinned spec JSON")?,
            out,
        ),
        _ => Err("unknown case".into()),
    }
}
fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();
    if !(args.len() == 4 || args.len() == 5) || args[1] != "--execute" {
        return Err(
            "usage: terrain_qualification_cancel --execute CASE NEW_OUT [PACKAGE_OR_SPEC]".into(),
        );
    }
    let out = PathBuf::from(&args[3]);
    fs::create_dir(&out)?;
    let started = json!({"case":args[2],"pid":std::process::id(),"release":!cfg!(debug_assertions),"gate_ns":GATE_NS});
    fs::write(
        out.join("started.json"),
        serde_json::to_vec_pretty(&started)?,
    )?;
    let value = if cfg!(debug_assertions) {
        json!({"status":"FAIL","error":"Release build required; no workload executed"})
    } else {
        match execute(&args[2], args.get(4).map(Path::new), &out) {
            Ok(value) => value,
            Err(e) => {
                json!({"status":"FAIL","error":e.to_string(),"scope":"setup/admission or execution failure; not a completed-case claim"})
            }
        }
    };
    let record = json!({"case":args[2],"pid":std::process::id(),"release":!cfg!(debug_assertions),"gate_ns":GATE_NS,"result":value});
    let bytes = serde_json::to_vec_pretty(&record)?;
    if bytes.len() > 64 << 10 {
        return Err("receipt exceeds 64KiB".into());
    }
    fs::write(out.join("result.json"), bytes)?;
    if record["result"]["status"] == "FAIL" {
        std::process::exit(1);
    }
    Ok(())
}
