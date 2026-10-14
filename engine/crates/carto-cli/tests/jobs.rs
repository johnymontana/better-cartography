//! `carto --events export`, `carto job list|cancel` through the real binary
//! (#497), across processes through the job journal (#538). Every `carto`
//! here journals under the test's own directory, never this Mac's.
use std::path::Path;
use std::process::Command;

fn carto(journal: &Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_carto"))
        .env("CARTO_JOB_JOURNAL_DIR", journal)
        .args(args)
        .output()
        .unwrap()
}

fn stdout(output: &std::process::Output) -> Vec<String> {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout.clone())
        .unwrap()
        .lines()
        .map(str::to_owned)
        .collect()
}

#[test]
fn events_export_prints_job_lines_and_job_list_sees_other_processes() {
    let dir = tempfile::tempdir().unwrap();
    let journal = dir.path().join("Jobs");
    let carto = |args: &[&str]| carto(&journal, args);
    let package = dir.path().join("Jobs.bcarto");
    let square = dir.path().join("square.geojson");
    std::fs::write(
        &square,
        r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{},
        "geometry":{"type":"Polygon","coordinates":[[[0,0],[1,0],[1,1],[0,1],[0,0]]]}}]}"#,
    )
    .unwrap();
    let p = package.to_str().unwrap();
    stdout(&carto(&["new", p, "--name", "Jobs"]));
    // The import is a journaled job too (#505): it journals under another
    // root, so that the lists below hold the exports only.
    let setup = dir.path().join("SetupJobs");
    stdout(&crate::carto(&setup, &["add", p, square.to_str().unwrap()]));
    assert_eq!(stdout(&carto(&["job", "list", p])), ["no jobs"]);

    // Process A: a keyed export, its job events on stdout.
    let out = dir.path().join("map.png");
    let keyed_export = [
        "--events",
        "export",
        p,
        "-o",
        out.to_str().unwrap(),
        "--width",
        "64",
        "--height",
        "64",
        "--idempotency-key",
        "op:cli:1",
    ];
    let lines = stdout(&carto(&keyed_export));
    let events: Vec<serde_json::Value> = lines
        .iter()
        .filter(|l| l.starts_with('{'))
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert!(events.len() >= 3, "{lines:?}");
    assert_eq!(events[0]["state"], "queued");
    assert_eq!(events[0]["idempotency_key"], "op:cli:1");
    assert_eq!(events[0]["label"], "Export map.png");
    let last = events.last().unwrap();
    assert_eq!(last["state"], "completed");
    assert_eq!(last["outputs"][0]["published"], true);
    assert!(lines.last().unwrap().starts_with("wrote "), "{lines:?}");
    assert!(out.exists());
    let id = last["id"].as_str().unwrap();

    // Other processes list A's job from the journal.
    let listed = stdout(&carto(&["job", "list", p]));
    assert_eq!(listed.len(), 1, "{listed:?}");
    assert!(
        listed[0].starts_with(&format!("{id} export completed Export map.png strips ")),
        "{listed:?}"
    );
    let json: serde_json::Value =
        serde_json::from_str(&stdout(&carto(&["job", "list", p, "--json"]))[0]).unwrap();
    assert_eq!(json.as_array().unwrap().len(), 1, "{json}");
    assert_eq!(json[0]["id"], id);
    assert_eq!(json[0]["state"], "completed");
    assert_eq!(
        stdout(&carto(&["job", "cancel", p, id])),
        ["already finished"]
    );
    let missing = carto(&["job", "cancel", p, "00000000-0000-4000-8000-000000000000"]);
    assert!(!missing.status.success());
    assert!(
        String::from_utf8_lossy(&missing.stderr).contains("job not found"),
        "{}",
        String::from_utf8_lossy(&missing.stderr)
    );

    // A retry of the keyed export from a new process starts nothing: it
    // reports the recorded job and does not write the file again.
    std::fs::remove_file(&out).unwrap();
    let retried = stdout(&carto(&keyed_export));
    assert_eq!(
        retried,
        [
            format!("existing job {id} completed"),
            format!("wrote {}", out.display())
        ],
        "no job events: nothing started"
    );
    assert!(!out.exists(), "the retry wrote nothing");
    assert_eq!(stdout(&carto(&["job", "list", p])).len(), 1);

    // Without a key, an export runs again; without --events, only the
    // command's own lines.
    let quiet = stdout(&carto(&["export", p, "-o", out.to_str().unwrap()]));
    assert!(quiet.iter().all(|l| !l.starts_with('{')), "{quiet:?}");
    assert!(quiet[0].starts_with("wrote "), "{quiet:?}");
    assert!(out.exists());
    assert_eq!(stdout(&carto(&["job", "list", p])).len(), 2);

    // A keyed export of a process that crashed mid-run (its journal file
    // is unlocked) is `unknown_effect`: the retry starts nothing and fails.
    let documents: Vec<_> = std::fs::read_dir(&journal).unwrap().collect();
    assert_eq!(documents.len(), 1, "one directory per document");
    let document = documents[0].as_ref().unwrap().path();
    let lost = "00000000-0000-4000-8000-0000000000aa";
    let record = |sequence: u32, state: &str| {
        format!(
            r#"{{"sequence":{sequence},"id":"{lost}","kind":"export","operation_id":"export.raster.run","idempotency_key":"op:cli:lost","label":"Export lost.png","state":"{state}","cancel_requested":false,"progress":null,"outputs":[],"result":null,"diagnostic":null,"recovery_directory":null}}"#
        )
    };
    std::fs::write(
        document.join("0000000000001-4000000-00000000.jsonl"),
        format!(
            "{{\"journal\":1,\"document_id\":\"{}\",\"pid\":4000000,\"started_unix\":1}}\n{}\n{}\n",
            document.file_name().unwrap().to_string_lossy(),
            record(1, "queued"),
            record(2, "running")
        ),
    )
    .unwrap();
    let lost_png = dir.path().join("lost.png");
    let failed = carto(&[
        "export",
        p,
        "-o",
        lost_png.to_str().unwrap(),
        "--idempotency-key",
        "op:cli:lost",
    ]);
    assert!(!failed.status.success());
    assert_eq!(
        String::from_utf8_lossy(&failed.stdout).trim(),
        format!("existing job {lost} unknown_effect")
    );
    let stderr = String::from_utf8_lossy(&failed.stderr);
    assert!(
        stderr.contains("(pid 4000000, started 1970-01-01T00:00:01Z) is gone"),
        "{stderr}"
    );
    assert!(!lost_png.exists());

    // Journaling off: a process sees no other's jobs.
    let off = Command::new(env!("CARGO_BIN_EXE_carto"))
        .env("CARTO_JOB_JOURNAL_DIR", "")
        .args(["job", "list", p])
        .output()
        .unwrap();
    assert_eq!(stdout(&off), ["no jobs"]);
}
