//! Explicit executable invocation and bounded version-1 JSONL transport (#331).
//! Fixture, schema and assertion behavior remains in carto-session.
use std::ffi::OsString;
use std::fs::File;
use std::io::{Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use carto_core::eval::EvalTask;
use carto_session::Session;
use carto_session::eval::{
    evaluate_assertions, evaluate_assertions_with_tools, generate_fixture, read_verified_tools,
    resolve_task,
};
use serde_json::{Value, json};

const MAX_LINE: usize = 1 << 20;
const MAX_LOG: usize = 8 << 20;
const MAX_MESSAGES: usize = 20_000;
pub(super) use crate::interrupt::{SignalGuard, interrupted};

pub(super) struct Options {
    pub task: PathBuf,
    pub runner: PathBuf,
    pub arguments: Vec<OsString>,
    pub output: Option<PathBuf>,
    pub root: Option<PathBuf>,
}

pub(super) fn run(options: Options) -> Result<()> {
    let _signals = SignalGuard::install()?;
    run_case(options)
}

pub(super) fn run_case(options: Options) -> Result<()> {
    let root = super::root_of(options.root, Some(&options.task))?.canonicalize()?;
    let document = super::read_yaml(&options.task).map_err(|r| super::report_error("task", &r))?;
    let task =
        carto_session::eval::parse_task(&document).map_err(|r| super::report_error("task", &r))?;
    let report = super::validate_parsed_task(&options.task, &task, &root);
    if !report.is_ok() {
        return Err(super::report_error("task", &report));
    }
    let executable = options
        .runner
        .canonicalize()
        .context("the explicit runner executable")?;
    if !executable.is_file() {
        bail!("the runner must be an executable file");
    }
    let output = options.output.unwrap_or_else(|| {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        root.join(".claude/evals")
            .join(format!("{}-{stamp}", task.id))
    });
    if let Some(parent) = output.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::create_dir(&output)
        .context("a fresh output directory (existing runs are never overwritten)")?;
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&output, std::fs::Permissions::from_mode(0o700))?;
    let output = output.canonicalize()?;
    let mut skill_read_checks = Vec::new();
    let mut prompt_checks = Vec::new();
    let answer = run_in_directory(
        &task,
        &root,
        &output,
        &executable,
        &options.arguments,
        &mut skill_read_checks,
        &mut prompt_checks,
    );
    let mut result = match &answer {
        Ok(value) => value.clone(),
        Err(error) => json!({"schema_version":1,"task_id":task.id,"passed":false,
            "qualification":"unqualified","code":"runner_failure","message":error.to_string()}),
    };
    result["skill_read_checks"] = json!(skill_read_checks);
    result["prompt_checks"] = json!(prompt_checks);
    private_json(&output.join("result.json"), &result)?;
    // No prompt/transcript/table values appear in public CLI diagnostics.
    println!(
        "{} {} artifacts {}",
        if answer.is_ok() {
            "passed"
        } else {
            "unqualified"
        },
        task.id,
        output.display()
    );
    answer.map(|_| ())
}

fn run_in_directory(
    task: &EvalTask,
    root: &Path,
    output: &Path,
    executable: &Path,
    arguments: &[OsString],
    skill_read_checks: &mut Vec<Value>,
    prompt_checks: &mut Vec<Value>,
) -> Result<Value> {
    let recipe = super::load_recipe(root, &task.fixture).context("the validated fixture recipe")?;
    let package = output.join("fixture.bcarto");
    let fixture = generate_fixture(&recipe, root, &package)?;
    private_json(
        &output.join("fixture-receipt.json"),
        &serde_json::to_value(&fixture)?,
    )?;
    if fixture.project_sha256 != recipe.project_sha256 {
        bail!("generated fixture differs from its frozen project checksum");
    }
    let task = resolve_task(task, &recipe, &package, &fixture)
        .map_err(|r| super::report_error("task", &r))?;
    // Preserve the exact user script/assertions actually sent, including resolved
    // fixture IDs. A later edit of the source YAML must not rewrite run evidence.
    private_json(
        &output.join("resolved-task.json"),
        &serde_json::to_value(&task)?,
    )?;
    let mut initial = Session::open_package(&package)?;
    let preconditions = evaluate_assertions(&mut initial, &task.preconditions, root, output);
    private_json(
        &output.join("preconditions.json"),
        &serde_json::to_value(&preconditions)?,
    )?;
    if preconditions.iter().any(|p| !p.passed) {
        bail!("fixture preconditions failed before inference");
    }
    drop(initial);
    let started = Instant::now();
    let deadline = started + Duration::from_secs(u64::from(task.budgets.wall_seconds));
    let mut process = RunnerProcess::spawn(executable, arguments, root, output)?;
    let execution = (|| {
        process.send(json!({"protocol":1,"type":"start","task_id":task.id,
            "package":package,"out_dir":output,"limits":task.budgets}))?;
        process.wait_for("ready", None, deadline)?;
        for (index, turn) in task.turns.iter().enumerate() {
            process.send(json!({"protocol":1,"type":"turn","index":index,"turn":turn}))?;
            process.pending_turn = Some(index);
            process.wait_for("turn_ready", Some(index), deadline)?;
            process.pending_turn = None;
        }
        process.finish(deadline)
    })();
    let done = match execution {
        Ok(done) => done,
        Err(error) => {
            // Stop is a protocol action first. Preserve a truthful terminal/partial
            // answer if supplied during cleanup; a killed process stays unqualified.
            let _ = process.send(json!({"protocol":1,"type":"stop"}));
            process.ignore_interrupts = true;
            // A signal can arrive during generation. Allow the stopped host to
            // settle callbacks and save the actual snapshot under load. This
            // cannot extend a task or turn a failed run into a qualified one.
            let grace = if interrupted() { 3 } else { 1 };
            let cleanup = Instant::now() + Duration::from_secs(grace);
            let partial = process.wait_for("done", None, cleanup).ok();
            if let Some(partial) = partial {
                private_json(&output.join("partial.json"), &partial)?;
            }
            return Err(error);
        }
    };
    private_json(&output.join("runner-done.json"), &done)?;
    *skill_read_checks = carto_session::eval::evaluate_skill_reads(
        &task.expected.required_skill_reads,
        &done["metadata"],
    );
    private_json(
        &output.join("skill-read-checks.json"),
        &json!({"schema_version":1,"checks":&*skill_read_checks}),
    )?;
    let skill_reads_ok = skill_read_checks
        .iter()
        .all(|check| check["passed"] == true);
    if done["task_id"] != task.id {
        bail!("runner final result names another task");
    }
    let expected = serde_json::to_value(task.expected.outcome)?;
    let outcome_matches = done["outcome"] == expected;
    verify_finish(&task, &done)?;
    let calls = done["tool_calls"]
        .as_u64()
        .context("done.tool_calls must be a nonnegative integer")?;
    if calls > u64::from(task.budgets.tool_calls) {
        bail!("runner exceeded the task tool-call budget");
    }
    if done["has_in_flight_effect"] != false || done["unknown_effect"] != false {
        bail!("the runner retains an in-flight or unknown external effect");
    }
    let final_package = output.join("final.bcarto");
    if done["package"].as_str() != final_package.to_str() {
        bail!("runner did not report the owned final package path");
    }
    let mut final_session =
        Session::open_package(&final_package).context("the actual runner result package")?;
    let written_document_id = final_session.document_id().to_string();
    if done["document_id"].as_str() != Some(written_document_id.as_str()) {
        bail!("runner metadata does not match the written document identity");
    }
    if done["saved_revision"].as_u64() != Some(final_session.revision()) {
        bail!("runner metadata does not match the written revision");
    }
    let verified_tools = read_verified_tools(
        output,
        done["verified_tool_artifact"]
            .as_str()
            .context("missing verified-tool artifact")?,
        done["verified_tool_artifact_sha256"]
            .as_str()
            .context("missing verified-tool hash")?,
        done["verified_tool_records"]
            .as_u64()
            .and_then(|n| usize::try_from(n).ok())
            .context("invalid verified-tool count")?,
    )
    .map_err(anyhow::Error::msg)?;
    verified_tools
        .validate_task_turns(&task)
        .map_err(anyhow::Error::msg)?;
    *prompt_checks = verified_tools.evaluate_prompt_checks(&task, &done["metadata"]);
    let assertions = evaluate_assertions_with_tools(
        &mut final_session,
        &task.expected.assertions,
        root,
        output,
        &verified_tools,
    );
    private_json(
        &output.join("assertions.json"),
        &serde_json::to_value(&assertions)?,
    )?;
    // Every failure below leaves the complete artifact set (skill-read checks,
    // assertions) behind, so a wrong disposition still shows its state effect.
    if !skill_reads_ok {
        bail!("one or more exact required skill-read receipts failed");
    }
    if prompt_checks.iter().any(|check| check["passed"] != true) {
        bail!("one or more prompt skill or operation restrictions failed");
    }
    if !outcome_matches {
        bail!("runner outcome does not match the frozen expected outcome");
    }
    if assertions.iter().any(|a| !a.passed) {
        bail!("one or more frozen state/file/image/verified-tool assertions failed");
    }
    let qualification = match done["provider_kind"].as_str() {
        Some("mock") => "mock-only",
        Some("local") if done["generation_started"] == true => "actual-model-run",
        Some("local") if done["generation_started"] == false => "local-prerequisite-only",
        _ => bail!("runner did not identify mock versus actual local inference"),
    };
    Ok(
        json!({"schema_version":1,"task_id":task.id,"passed":true,"qualification":qualification,
        "task_artifact":"resolved-task.json",
        "task_completed":done["outcome"]=="completed",
        "routine_completion":qualification=="actual-model-run" && done["outcome"]=="completed",
        "wall_ms":started.elapsed().as_millis(),
        "tool_calls":calls,"verified_tool_records":verified_tools.len(),
        "runner":done,"fixture":fixture,"assertions":assertions}),
    )
}

pub(super) fn private_json(path: &Path, value: &Value) -> Result<()> {
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    serde_json::to_writer_pretty(&mut file, value)?;
    writeln!(file)?;
    Ok(())
}

enum PipeEvent {
    Message(Value),
    Eof,
    Error(&'static str),
}
struct RunnerProcess {
    child: Child,
    input: Option<SyncSender<Vec<u8>>>,
    events: Receiver<PipeEvent>,
    threads: Vec<JoinHandle<()>>,
    log: File,
    log_bytes: usize,
    messages: usize,
    reaped: bool,
    ignore_interrupts: bool,
    pending_turn: Option<usize>,
}

impl RunnerProcess {
    fn spawn(
        executable: &Path,
        arguments: &[OsString],
        root: &Path,
        output: &Path,
    ) -> Result<Self> {
        // Open all artifact files before spawning. An output/disk failure must
        // not strand a child while construction returns early.
        let mut stderr_log = std::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(output.join("stderr.log"))?;
        let log = std::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(output.join("events.jsonl"))?;
        let mut child = Command::new(executable)
            .args(arguments)
            .current_dir(root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0)
            .spawn()
            .context("launching the explicit headless runner")?;
        let stdin = child.stdin.take().context("runner stdin")?;
        let stdout = child.stdout.take().context("runner stdout")?;
        let stderr = child.stderr.take().context("runner stderr")?;
        let (input, writes) = mpsc::sync_channel::<Vec<u8>>(8);
        let (send, events) = mpsc::sync_channel(64);
        // Construct cleanup ownership before creating any worker. A native
        // thread-creation failure must kill/reap the already-spawned process
        // and join earlier workers, rather than stranding a child on Err.
        let mut process = Self {
            child,
            input: Some(input),
            events,
            threads: Vec::new(),
            log,
            log_bytes: 0,
            messages: 0,
            reaped: false,
            ignore_interrupts: false,
            pending_turn: None,
        };
        let writer_events = send.clone();
        let writer = std::thread::Builder::new()
            .name("eval-runner-input".into())
            .spawn(move || {
                let mut stdin = stdin;
                for bytes in writes {
                    if stdin.write_all(&bytes).is_err() {
                        let _ = writer_events.send(PipeEvent::Error("runner stdin closed"));
                        break;
                    }
                }
            })
            .context("creating the bounded runner input worker")?;
        process.threads.push(writer);
        let reader = std::thread::Builder::new()
            .name("eval-runner-output".into())
            .spawn(move || read_events(stdout, send))
            .context("creating the bounded runner output worker")?;
        process.threads.push(reader);
        let errors = std::thread::Builder::new()
            .name("eval-runner-errors".into())
            .spawn(move || {
                let mut stderr = stderr;
                let mut buffer = [0_u8; 16 * 1024];
                let mut remaining = MAX_LOG;
                while let Ok(read) = stderr.read(&mut buffer) {
                    if read == 0 {
                        break;
                    }
                    let keep = read.min(remaining);
                    let _ = stderr_log.write_all(&buffer[..keep]);
                    remaining -= keep;
                }
            })
            .context("creating the bounded runner diagnostics worker")?;
        process.threads.push(errors);
        Ok(process)
    }

    fn send(&self, value: Value) -> Result<()> {
        // The previous acknowledgement may have raced the signal while
        // next() was waiting. Do not issue a subsequent turn or Finish.
        if interrupted() && value["type"] != "stop" {
            bail!("runner invocation interrupted");
        }
        let mut bytes = serde_json::to_vec(&value)?;
        if bytes.len() > MAX_LINE {
            bail!("request exceeds the protocol line limit");
        }
        bytes.push(b'\n');
        self.input
            .as_ref()
            .context("runner stdin is closed")?
            .try_send(bytes)
            .context("runner writer stopped")
    }

    fn next(&mut self, deadline: Instant) -> Result<PipeEvent> {
        let event = loop {
            if !self.ignore_interrupts && interrupted() {
                bail!("runner invocation interrupted");
            }
            let remaining = deadline
                .checked_duration_since(Instant::now())
                .context("runner wall-clock deadline exceeded")?;
            match self
                .events
                .recv_timeout(remaining.min(Duration::from_millis(50)))
            {
                Ok(event) => break event,
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => bail!("runner closed its protocol"),
            }
        };
        if let PipeEvent::Message(value) = &event {
            self.messages += 1;
            if self.messages > MAX_MESSAGES {
                bail!("runner exceeded the protocol message budget");
            }
            let bytes = serde_json::to_vec(value)?;
            self.log_bytes += bytes.len() + 1;
            if self.log_bytes > MAX_LOG {
                bail!("runner exceeded the bounded event artifact size");
            }
            self.log.write_all(&bytes)?;
            writeln!(self.log)?;
            validate_message(value)?;
        }
        Ok(event)
    }

    fn wait_for(&mut self, kind: &str, index: Option<usize>, deadline: Instant) -> Result<Value> {
        loop {
            match self.next(deadline)? {
                PipeEvent::Message(value) => {
                    if value["type"] == kind {
                        if index.is_some_and(|i| value["index"].as_u64() != Some(i as u64)) {
                            bail!("runner turn acknowledgement is out of order");
                        }
                        return Ok(value);
                    }
                    // The stdin reader cancels generation before the actor
                    // processes Stop. That turn can still acknowledge once.
                    // Only drain its exact index on the unqualified path.
                    if self.ignore_interrupts
                        && kind == "done"
                        && value["type"] == "turn_ready"
                        && self
                            .pending_turn
                            .is_some_and(|i| value["index"] == i as u64)
                    {
                        self.pending_turn = None;
                        continue;
                    }
                    if value["type"] != "event" {
                        bail!("unexpected runner protocol message while waiting for {kind}");
                    }
                }
                PipeEvent::Eof => bail!("runner exited before {kind}"),
                PipeEvent::Error(error) => bail!("{error}"),
            }
        }
    }

    fn finish(&mut self, deadline: Instant) -> Result<Value> {
        self.send(json!({"protocol":1,"type":"finish"}))?;
        let done = self.wait_for("done", None, deadline)?;
        // The task's single wall-clock budget includes the runner releasing
        // its resources and exiting. A terminal message alone cannot qualify it.
        self.input.take();
        match self.next(deadline)? {
            PipeEvent::Eof => {}
            _ => bail!("runner sent further messages after its single final result"),
        }
        loop {
            if let Some(status) = self.child.try_wait()? {
                // The just-exited leader may have left a helper holding stderr.
                // Retire that owned group now, before lengthy state assertions;
                // Drop must never signal a long-reaped PID that could be reused.
                unsafe {
                    libc::kill(-(self.child.id() as i32), libc::SIGKILL);
                }
                self.reaped = true;
                if !status.success() {
                    bail!("runner exited unsuccessfully after its result");
                }
                return Ok(done);
            }
            if Instant::now() >= deadline {
                bail!("runner did not exit after its result");
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

impl Drop for RunnerProcess {
    fn drop(&mut self) {
        self.input.take();
        // This is the process group created by spawn, never a caller/model PID.
        if !self.reaped {
            unsafe {
                libc::kill(-(self.child.id() as i32), libc::SIGKILL);
            }
            let _ = self.child.wait();
        }
        // Dropping the receiver lets bounded reader sends exit during cleanup.
        let (_, empty) = mpsc::channel();
        let old = std::mem::replace(&mut self.events, empty);
        drop(old);
        for thread in self.threads.drain(..) {
            let _ = thread.join();
        }
    }
}

fn verify_finish(task: &EvalTask, done: &Value) -> Result<()> {
    if task.expected.require_finish {
        let last = task
            .turns
            .iter()
            .rposition(|t| matches!(t, carto_core::eval::Turn::Prompt { .. }));
        if done["completion"] != "done"
            || done["generation_started"] != true
            || last.is_none()
            || done["completion_turn_index"].as_u64() != last.map(|i| i as u64)
        {
            bail!("the final prompt requires an actual finish(done) control completion");
        }
    }
    Ok(())
}

fn validate_message(value: &Value) -> Result<()> {
    let object = value
        .as_object()
        .context("runner message must be an object")?;
    if value["protocol"] != 1 {
        bail!("runner protocol version is invalid");
    }
    let required: &[&str] = match value["type"].as_str() {
        Some("ready") => &[
            "protocol",
            "type",
            "document_id",
            "provider_kind",
            "prerequisite_unavailable",
        ],
        Some("turn_ready") => &["protocol", "type", "index"],
        Some("event") => &[
            "protocol",
            "type",
            "run_id",
            "document_id",
            "revision",
            "event",
        ],
        Some("done") => &[
            "protocol",
            "type",
            "task_id",
            "outcome",
            "package",
            "document_id",
            "saved_revision",
            "tool_calls",
            "has_in_flight_effect",
            "unknown_effect",
            "provider_kind",
            "generation_started",
            "metadata",
            "verified_tool_artifact",
            "verified_tool_artifact_sha256",
            "verified_tool_records",
        ],
        _ => bail!("unknown runner message type"),
    };
    let optional: &[&str] = if value["type"] == "done" {
        &["completion", "completion_turn_index"]
    } else {
        &[]
    };
    if required.iter().any(|key| !object.contains_key(*key))
        || object
            .keys()
            .any(|key| !required.contains(&key.as_str()) && !optional.contains(&key.as_str()))
    {
        bail!("runner message fields do not match protocol v1");
    }
    if object.get("completion").is_some_and(|v| {
        !v.is_null() && !matches!(v.as_str(), Some("done" | "blocked" | "refused"))
    }) || object
        .get("completion_turn_index")
        .is_some_and(|v| !v.is_null() && v.as_u64().is_none_or(|n| n > u64::from(u32::MAX)))
    {
        bail!("invalid runner finish evidence");
    }
    for key in [
        "document_id",
        "run_id",
        "task_id",
        "event",
        "package",
        "verified_tool_artifact",
        "verified_tool_artifact_sha256",
    ] {
        if object
            .get(key)
            .is_some_and(|field| field.as_str().is_none_or(str::is_empty))
        {
            bail!("invalid runner string field");
        }
    }
    for key in [
        "index",
        "revision",
        "saved_revision",
        "tool_calls",
        "verified_tool_records",
    ] {
        if object
            .get(key)
            .is_some_and(|field| field.as_u64().is_none())
        {
            bail!("invalid runner integer field");
        }
    }
    for key in [
        "prerequisite_unavailable",
        "has_in_flight_effect",
        "unknown_effect",
        "generation_started",
    ] {
        if object.get(key).is_some_and(|field| !field.is_boolean()) {
            bail!("invalid runner boolean field");
        }
    }
    if object
        .get("provider_kind")
        .is_some_and(|field| !matches!(field.as_str(), Some("mock" | "local")))
    {
        bail!("invalid runner provider kind");
    }
    if object.get("outcome").is_some_and(|outcome| {
        !matches!(
            outcome.as_str(),
            Some("completed" | "clarification" | "proposal" | "refused" | "unavailable")
        )
    }) {
        bail!("invalid runner outcome");
    }
    if object.get("metadata").is_some_and(|metadata| {
        metadata["schema_version"] != 1
            || metadata["provider_kind"] != value["provider_kind"]
            || !metadata["hardware"].is_object()
    }) {
        bail!("invalid runner reproducibility metadata");
    }
    Ok(())
}

fn read_events(mut stdout: impl Read, sender: mpsc::SyncSender<PipeEvent>) {
    let mut buffer = [0_u8; 16 * 1024];
    let mut line = Vec::new();
    loop {
        let read = match stdout.read(&mut buffer) {
            Ok(0) => {
                let event = if line.is_empty() {
                    PipeEvent::Eof
                } else {
                    PipeEvent::Error("truncated runner JSONL at EOF")
                };
                let _ = sender.send(event);
                return;
            }
            Ok(read) => read,
            Err(_) => {
                let _ = sender.send(PipeEvent::Error("runner stdout failed"));
                return;
            }
        };
        for byte in &buffer[..read] {
            if *byte == b'\n' {
                if line.last() == Some(&b'\r') {
                    line.pop();
                }
                let value = match serde_json::from_slice(&line) {
                    Ok(value) => value,
                    Err(_) => {
                        let _ = sender.send(PipeEvent::Error("malformed runner JSONL"));
                        return;
                    }
                };
                if sender.send(PipeEvent::Message(value)).is_err() {
                    return;
                }
                line.clear();
            } else {
                if line.len() >= MAX_LINE {
                    let _ = sender.send(PipeEvent::Error("runner JSONL line exceeds limit"));
                    return;
                }
                line.push(*byte);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finish_requires_the_final_prompt_actual_control_and_generation() {
        let mut task: EvalTask = serde_json::from_value(json!({"schema_version":1,"id":"finish","title":"Finish","domain":"layer","fixture":"empty",
            "turns":[{"turn":"prompt","text":"First"},{"turn":"host_context","context":{}},{"turn":"prompt","text":"Last"}],
            "expected":{"outcome":"completed","require_finish":true,"assertions":[]},
            "budgets":{"wall_seconds":10,"tool_calls":10},"provenance":{"established_by":"conformance","reference":"layer_tree_list_matches_session"}})).unwrap();
        for done in [
            json!({}),
            json!({"completion":null}),
            json!({"completion":"done","completion_turn_index":0,"generation_started":true}),
            json!({"completion":"done","completion_turn_index":2,"generation_started":false}),
            json!({"completion":"blocked","completion_turn_index":2,"generation_started":true}),
        ] {
            assert!(verify_finish(&task, &done).is_err(), "{done}");
        }
        assert!(
            verify_finish(
                &task,
                &json!({"completion":"done","completion_turn_index":2,"generation_started":true})
            )
            .is_ok()
        );
        task.expected.require_finish = false;
        assert!(
            verify_finish(&task, &json!({})).is_ok(),
            "legacy runner remains usable"
        );
    }

    #[test]
    fn framing_rejects_oversized_truncated_and_non_json_lines() {
        for (bytes, expected) in [
            (vec![b'x'; MAX_LINE + 1], "runner JSONL line exceeds limit"),
            (
                b"{\"protocol\":1}".to_vec(),
                "truncated runner JSONL at EOF",
            ),
            (b"invalid\n".to_vec(), "malformed runner JSONL"),
        ] {
            let (sender, receiver) = mpsc::sync_channel(2);
            read_events(std::io::Cursor::new(bytes), sender);
            match receiver.recv().unwrap() {
                PipeEvent::Error(actual) => assert_eq!(actual, expected),
                _ => panic!("invalid IPC must not become a result"),
            }
        }
    }

    #[test]
    fn two_document_transports_do_not_mix_responses() {
        let root = tempfile::tempdir().unwrap();
        let a = tempfile::tempdir().unwrap();
        let b = tempfile::tempdir().unwrap();
        let mut first =
            RunnerProcess::spawn(Path::new("/bin/cat"), &[], root.path(), a.path()).unwrap();
        let mut second =
            RunnerProcess::spawn(Path::new("/bin/cat"), &[], root.path(), b.path()).unwrap();
        first
            .send(json!({"protocol":1,"type":"ready","document_id":"a","provider_kind":"mock","prerequisite_unavailable":false}))
            .unwrap();
        second
            .send(json!({"protocol":1,"type":"ready","document_id":"b","provider_kind":"mock","prerequisite_unavailable":false}))
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        assert_eq!(
            first.wait_for("ready", None, deadline).unwrap()["document_id"],
            "a"
        );
        assert_eq!(
            second.wait_for("ready", None, deadline).unwrap()["document_id"],
            "b"
        );
    }

    #[test]
    fn terminal_result_requires_eof_and_successful_exit_within_the_task_budget() {
        let root = tempfile::tempdir().unwrap();
        let done = json!({"protocol":1,"type":"done","task_id":"fixture","outcome":"completed",
            "package":"final.bcarto","document_id":"fixture","saved_revision":0,"tool_calls":0,
            "has_in_flight_effect":false,"unknown_effect":false,"provider_kind":"mock",
            "generation_started":true,"metadata":{"schema_version":1,"hardware":{},"provider_kind":"mock"},
            "verified_tool_artifact":"verified-tools.jsonl","verified_tool_artifact_sha256":"test",
            "verified_tool_records":0});
        for (exit_script, budget, expected_error) in [
            ("sleep 3", 30, None),
            ("printf '%s\\n' \"$1\"", 30, Some("further messages")),
            ("exit 1", 30, Some("exited unsuccessfully")),
            ("sleep 60", 1, Some("deadline exceeded")),
        ] {
            let out = tempfile::tempdir().unwrap();
            let script = format!(
                "IFS= read -r finish || exit 1; printf '%s\\n' \"$1\"; cat >/dev/null; {exit_script}"
            );
            let args = [
                "-c".into(),
                script.into(),
                "runner".into(),
                done.to_string().into(),
            ];
            let mut process =
                RunnerProcess::spawn(Path::new("/bin/sh"), &args, root.path(), out.path()).unwrap();
            let result = process.finish(Instant::now() + Duration::from_secs(budget));
            if let Some(reason) = expected_error {
                let message = result.unwrap_err().to_string();
                assert!(message.contains(reason), "{exit_script}: {message}");
            } else {
                assert_eq!(result.unwrap(), done);
            }
        }
    }

    #[test]
    fn unresponsive_child_is_killed_and_reaped_on_timeout() {
        let root = tempfile::tempdir().unwrap();
        let out = tempfile::tempdir().unwrap();
        let args = [OsString::from("30")];
        let mut process =
            RunnerProcess::spawn(Path::new("/bin/sleep"), &args, root.path(), out.path()).unwrap();
        let pid = process.child.id();
        let began = Instant::now();
        assert!(
            process
                .wait_for("ready", None, began + Duration::from_millis(50))
                .is_err()
        );
        drop(process);
        assert!(began.elapsed() < Duration::from_secs(2));
        // Read-only existence check; the owned child was reaped, not detached.
        assert_eq!(unsafe { libc::kill(pid as i32, 0) }, -1);
        assert_eq!(
            std::io::Error::last_os_error().raw_os_error(),
            Some(libc::ESRCH)
        );
    }

    #[test]
    fn a_forged_success_cannot_ignore_protocol_version_or_turn_order() {
        let root = tempfile::tempdir().unwrap();
        let out = tempfile::tempdir().unwrap();
        let mut process =
            RunnerProcess::spawn(Path::new("/bin/cat"), &[], root.path(), out.path()).unwrap();
        process.send(json!({"protocol":2,"type":"ready"})).unwrap();
        assert!(
            process
                .wait_for("ready", None, Instant::now() + Duration::from_secs(2))
                .is_err()
        );
        process
            .send(json!({"protocol":1,"type":"turn_ready","index":3}))
            .unwrap();
        assert!(
            process
                .wait_for(
                    "turn_ready",
                    Some(2),
                    Instant::now() + Duration::from_secs(2)
                )
                .is_err()
        );
    }

    #[test]
    fn invalid_or_extra_fields_cannot_be_a_truthful_completion_receipt() {
        for message in [
            json!({"protocol":1,"type":"ready","document_id":"a","provider_kind":"mock","prerequisite_unavailable":"false"}),
            json!({"protocol":1,"type":"turn_ready","index":0,"claimed_success":true}),
            json!({"protocol":1,"type":"done","outcome":"completed"}),
            json!({"protocol":1,"type":"event","run_id":"a","document_id":"b","revision":-1,"event":"ended"}),
        ] {
            assert!(validate_message(&message).is_err());
        }
    }

    #[test]
    fn an_early_crash_is_reaped_and_never_becomes_a_result() {
        let root = tempfile::tempdir().unwrap();
        let out = tempfile::tempdir().unwrap();
        let mut process =
            RunnerProcess::spawn(Path::new("/usr/bin/false"), &[], root.path(), out.path())
                .unwrap();
        let pid = process.child.id();
        assert!(
            process
                .wait_for("ready", None, Instant::now() + Duration::from_secs(2))
                .is_err()
        );
        drop(process);
        assert_eq!(unsafe { libc::kill(pid as i32, 0) }, -1);
    }
}
