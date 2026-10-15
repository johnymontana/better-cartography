//! `carto job list|cancel` and the job events `carto --events export`
//! prints (#497). The registry is the session's (`Session::job_list`,
//! `Session::cancel_job`); a CLI process has its own session, which reads
//! every other process's jobs of the same document from the job journal
//! (#538, `carto_session::JobJournal`). The explicit CLI host command uses
//! #683's authenticated local owner transport. Agent/FFI policy is unchanged.

use std::io::Write;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result};
use carto_session::{JobEvent, JobObserver, JobRecord, JobState, Session};
use clap::Subcommand;

#[derive(Subcommand)]
pub(crate) enum JobAction {
    /// List the jobs of the package's document, from every process that
    /// journals them (other `carto` processes, the app):
    /// `<id> <kind> <state> <label> [stage done/total]`, or with --json the
    /// records as a JSON array (schemas/jobs.schema.json). A job whose process
    /// is gone before it reported an end is `unknown_effect`.
    List {
        package: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Ask a job to stop; prints `acknowledged` or `already finished`.
    /// For another process, use its exact owner/registry/registration over a
    /// private local socket authenticated to this OS account. An unreachable or
    /// stale owner is an error, never an effect retry. Acknowledgement does not
    /// mean physical teardown or undo a published file. --json reports those
    /// facts separately; a logical unknown-effect outcome is never called done.
    Cancel {
        package: PathBuf,
        job_id: String,
        #[arg(long)]
        json: bool,
    },
}

pub(crate) fn run(action: JobAction) -> Result<()> {
    match action {
        JobAction::List { package, json } => {
            let s = crate::open_cli_session(&package)?;
            for line in list(&s, json)? {
                println!("{line}");
            }
        }
        JobAction::Cancel {
            package,
            job_id,
            json,
        } => {
            let mut s = crate::open_cli_session(&package)?;
            let receipt = carto_session::cancel_job_from_local_host(&mut s, &job_id)
                .with_context(|| format!("cancelling job {job_id}"))?;
            if json {
                println!("{}", serde_json::to_string(&receipt)?);
            } else {
                println!("{}", cancellation_message(&receipt)?);
            }
            if receipt.state == JobState::UnknownEffect {
                anyhow::bail!(
                    "job outcome remains unknown; inspect the original job before any retry"
                );
            }
        }
    }
    Ok(())
}

/// One line per job, `no jobs` when there is none; or one JSON array.
pub(crate) fn list(s: &Session, json: bool) -> Result<Vec<String>> {
    let records = s.job_list();
    if json {
        return Ok(vec![serde_json::to_string(&records)?]);
    }
    if records.is_empty() {
        return Ok(vec!["no jobs".into()]);
    }
    Ok(records.iter().map(line).collect())
}

fn line(r: &JobRecord) -> String {
    let mut out = format!(
        "{} {} {} {}",
        r.id,
        r.kind.as_str(),
        r.state.as_str(),
        r.label
    );
    if let Some(p) = &r.progress {
        let total = p.total.map_or_else(|| "?".to_string(), |t| t.to_string());
        out.push_str(&format!(" {} {}/{total}", p.stage, p.done));
    }
    out
}

#[cfg(test)]
pub(crate) fn cancel(s: &mut Session, job_id: &str) -> Result<&'static str> {
    let acknowledged = s
        .cancel_job(job_id)
        .with_context(|| format!("cancelling job {job_id}"))?;
    Ok(if acknowledged {
        "acknowledged"
    } else {
        "already finished"
    })
}

fn cancellation_message(receipt: &carto_session::JobCancellationReceipt) -> Result<&'static str> {
    if receipt.state == JobState::UnknownEffect {
        anyhow::bail!(
            "job outcome remains unknown; cancellation was not acknowledged; inspect the original job"
        );
    }
    Ok(if receipt.acknowledged {
        "acknowledged"
    } else {
        "already finished"
    })
}

/// The job an export with an already recorded idempotency key returned
/// (#538): `existing job <id> <state>`, then `wrote <path>` per published
/// output. A failed, cancelled or unknown-effect job is an error (exit 1)
/// with its diagnostic; a queued, running, cancelling or completed one is
/// not.
pub(crate) fn existing_export(record: &JobRecord) -> Result<()> {
    println!("existing job {} {}", record.id, record.state.as_str());
    for output in record.outputs.iter().filter(|o| o.published) {
        println!("wrote {}", output.path.display());
    }
    match record.state {
        JobState::Failed | JobState::Cancelled | JobState::UnknownEffect => anyhow::bail!(
            "export job {} {}: {}",
            record.id,
            record.state.as_str(),
            record.diagnostic.as_deref().unwrap_or("no diagnostic")
        ),
        _ => Ok(()),
    }
}

/// Prints each job event as one JSON line (`carto --events export`). Job
/// events have an `id` and a `sequence`, change events a `revision`.
pub(crate) struct EventLines<W: Write + Send>(pub(crate) Mutex<W>);

impl<W: Write + Send> JobObserver for EventLines<W> {
    fn job_event(&self, event: &JobEvent) {
        let mut out = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Ok(json) = serde_json::to_string(event) {
            let _ = writeln!(out, "{json}");
            let _ = out.flush();
        }
    }
}

/// With `--events`, print the session's job events on stdout.
pub(crate) fn print_events(s: &Session, events: bool) {
    if events {
        s.set_job_observer(Some(Arc::new(EventLines(Mutex::new(std::io::stdout())))));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use carto_session::{JobRequest, RasterExportOptions};
    use std::sync::mpsc;
    use std::time::Duration;

    const SQUARE: &str = r#"{"type":"FeatureCollection","features":[{"type":"Feature",
        "properties":{},"geometry":{"type":"Polygon",
        "coordinates":[[[0,0],[10,0],[10,10],[0,10],[0,0]]]}}]}"#;

    fn session(dir: &std::path::Path) -> Session {
        let path = dir.join("square.geojson");
        std::fs::write(&path, SQUARE).unwrap();
        let mut s = Session::new("jobs");
        s.import_vector(&path, None).unwrap();
        s
    }

    fn tall() -> RasterExportOptions {
        RasterExportOptions {
            size: carto_session::ExportSize::Pixels {
                width: 64,
                height: 2048,
                dpi: 72.,
            },
            ..RasterExportOptions::default()
        }
    }

    /// The request `carto export` builds for `out` (see `Command::Export`).
    fn cli_request(out: &std::path::Path) -> JobRequest {
        JobRequest {
            idempotency_key: None,
            label: Some(format!(
                "Export {}",
                out.file_name().unwrap().to_string_lossy()
            )),
        }
    }

    /// An export started through the CLI's export entry point
    /// (`run_registered`, which `export_legacy` calls) is listed and
    /// cancelled by the `carto job list|cancel` code (`list`, `cancel`) of
    /// the same process, and ends cancelled with no file. A second
    /// process's session (same journal root) lists it running and cannot
    /// cancel it (#538).
    #[test]
    fn job_commands_list_and_cancel_a_running_export() {
        let dir = tempfile::tempdir().unwrap();
        let journal = dir.path().join("Jobs");
        let package = dir.path().join("jobs.carto");
        // The fixture's import is a job of its own session (#505); this
        // process opens the saved package afresh, as `carto` does.
        session(dir.path()).save_package(&package).unwrap();
        let mut s = crate::open_cli_session_in(&package, Some(journal.clone())).unwrap();
        assert_eq!(list(&s, false).unwrap(), ["no jobs"]);
        let job = s.prepare_raster_export(&tall()).unwrap();
        let jobs = s.jobs();
        let path = dir.path().join("tall.png");
        let request = cli_request(&path);
        let (reached, at_strip) = mpsc::channel();
        let (release, released) = mpsc::channel::<()>();
        let (done, finished) = mpsc::channel();
        let target = path.clone();
        std::thread::spawn(move || {
            let result = job.run_registered(&jobs, request, &target, &mut |p| {
                if p.done_rows == 1 {
                    reached.send(()).unwrap();
                    released
                        .recv_timeout(Duration::from_secs(5))
                        .expect("released");
                }
                true
            });
            let _ = done.send(result.map(|_| ()));
        });
        at_strip
            .recv_timeout(Duration::from_secs(5))
            .expect("the export runs");

        // `carto job list`: one running export, as text and as JSON.
        let lines = list(&s, false).unwrap();
        assert_eq!(lines.len(), 1, "{lines:?}");
        let id = lines[0].split(' ').next().unwrap().to_string();
        assert!(
            lines[0].starts_with(&format!("{id} export running Export tall.png strips 1/")),
            "{lines:?}"
        );
        let json: serde_json::Value = serde_json::from_str(&list(&s, true).unwrap()[0]).unwrap();
        assert_eq!(json.as_array().unwrap().len(), 1);
        assert_eq!(json[0]["id"], id.as_str());
        assert_eq!(json[0]["operation_id"], "export.raster.run");
        assert_eq!(json[0]["state"], "running");

        // A second `carto` process opens the package in its own session and
        // lists the running export from the journal (#538); its cancel is
        // refused, naming this process.
        let mut other = crate::open_cli_session_in(&package, Some(journal)).unwrap();
        let seen = list(&other, false).unwrap();
        assert_eq!(seen.len(), 1, "{seen:?}");
        assert!(
            seen[0].starts_with(&format!("{id} export running Export tall.png strips 1/")),
            "{seen:?}"
        );
        let refused = format!("{:#}", cancel(&mut other, &id).unwrap_err());
        assert!(
            refused.contains(&format!("another process (pid {})", std::process::id())),
            "{refused}"
        );

        // `carto job cancel`: acknowledged at once, teardown reported
        // separately.
        assert_eq!(cancel(&mut s, &id).unwrap(), "acknowledged");
        let json: serde_json::Value = serde_json::from_str(&list(&s, true).unwrap()[0]).unwrap();
        assert_eq!(json[0]["state"], "cancelling");
        assert_eq!(
            cancel(&mut s, &id).unwrap(),
            "acknowledged",
            "still cancelling"
        );
        release.send(()).unwrap();
        let result = finished
            .recv_timeout(Duration::from_secs(5))
            .expect("the export ends");
        assert!(result.is_err(), "the cancelled export returns an error");
        assert!(!path.exists(), "nothing is published");
        let lines = list(&s, false).unwrap();
        assert!(
            lines[0].starts_with(&format!("{id} export cancelled Export tall.png")),
            "{lines:?}"
        );
        assert_eq!(cancel(&mut s, &id).unwrap(), "already finished");
        assert_eq!(cancel(&mut other, &id).unwrap(), "already finished");
        assert!(
            list(&other, false).unwrap()[0]
                .starts_with(&format!("{id} export cancelled Export tall.png"))
        );
        assert!(cancel(&mut s, "missing").is_err());
        assert_eq!(s.job_record(&id).unwrap().state, JobState::Cancelled);
    }

    #[derive(Clone, Default)]
    struct Buffer(Arc<Mutex<Vec<u8>>>);
    impl Write for Buffer {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn export_prints_job_events_with_events_flag() {
        let dir = tempfile::tempdir().unwrap();
        let s = session(dir.path());
        let buffer = Buffer::default();
        s.set_job_observer(Some(Arc::new(EventLines(Mutex::new(buffer.clone())))));
        let path = dir.path().join("map.png");
        s.export_raster(&path, &tall(), &mut |_| true).unwrap();
        let text = String::from_utf8(buffer.0.lock().unwrap().clone()).unwrap();
        let events: Vec<serde_json::Value> = text
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert!(events.len() >= 3, "{text}");
        assert_eq!(events[0]["state"], "queued");
        assert_eq!(events[0]["operation_id"], "export.raster.run");
        assert!(events[0].get("revision").is_none(), "no change event");
        let last = events.last().unwrap();
        assert_eq!(last["state"], "completed");
        assert_eq!(last["outputs"][0]["path"], path.to_string_lossy().as_ref());
        assert!(events.iter().all(|e| e["id"] == events[0]["id"]));
        let sequences: Vec<u64> = events
            .iter()
            .map(|e| e["sequence"].as_u64().unwrap())
            .collect();
        assert!(sequences.windows(2).all(|w| w[0] < w[1]));
    }
}
