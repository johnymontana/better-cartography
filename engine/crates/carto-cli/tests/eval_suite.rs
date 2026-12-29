//! OS interruption of a directory run is a transport control, not model evidence.
#![cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

struct OwnedCli(Child);
impl Drop for OwnedCli {
    fn drop(&mut self) {
        if self.0.try_wait().ok().flatten().is_none() {
            // Keep CLI cleanup live even if a test assertion fails.
            unsafe {
                libc::kill(self.0.id() as i32, libc::SIGTERM);
            }
            let deadline = Instant::now() + Duration::from_secs(3);
            while Instant::now() < deadline {
                if self.0.try_wait().ok().flatten().is_some() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

#[test]
fn interrupted_directory_run_retains_unattempted_rows_and_never_starts_another_runner() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let fixtures = root.join("evals/fixtures");
    std::fs::create_dir_all(&fixtures).unwrap();
    std::fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../evals/fixtures/empty.fixture.yaml"),
        fixtures.join("empty.fixture.yaml"),
    )
    .unwrap();
    let selected = root.join("cases");
    std::fs::create_dir(&selected).unwrap();
    for id in ["a-first", "b-unattempted"] {
        std::fs::write(selected.join(format!("{id}.yaml")), serde_json::json!({
            "schema_version":1,"id":id,"title":"Transport interruption control","domain":"layer","fixture":"empty",
            "turns":[{"turn":"prompt","text":"Wait for the transport control."}],
            "expected":{"outcome":"completed","assertions":[]},"budgets":{"wall_seconds":30,"tool_calls":4},
            "provenance":{"established_by":"conformance","reference":"layer_tree_list_matches_session"}
        }).to_string()).unwrap();
    }
    let helper = root.join("transport-only.py");
    let launches = root.join("launches");
    let waiting = root.join("waiting");
    std::fs::write(&helper, r#"#!/usr/bin/env python3
import json,os,sys
from pathlib import Path
with Path(sys.argv[1]).open('a') as log: log.write(str(os.getpid())+'\n')
for line in sys.stdin:
    request=json.loads(line)
    if request['type']=='start':
        print(json.dumps({'protocol':1,'type':'ready','document_id':'transport-only','provider_kind':'mock','prerequisite_unavailable':False}),flush=True)
    elif request['type']=='turn':
        index = request['index']
        Path(sys.argv[2]).write_text('waiting for CLI Stop')
    elif request['type']=='stop':
        # The running turn can end before the actor drains the Stop request.
        print(json.dumps({'protocol':1,'type':'turn_ready','index':index}))
        print(json.dumps({'protocol':1,'type':'done','task_id':'a-first','outcome':'refused',
            'package':'final.bcarto','document_id':'transport-only','saved_revision':0,'tool_calls':0,
            'has_in_flight_effect':False,'unknown_effect':False,'provider_kind':'mock',
            'generation_started':True,'metadata':{'schema_version':1,'provider_kind':'mock','hardware':{}},
            'verified_tool_artifact':'tools.jsonl','verified_tool_artifact_sha256':'test','verified_tool_records':0}))
        break
"#).unwrap();
    std::fs::set_permissions(&helper, std::fs::Permissions::from_mode(0o700)).unwrap();
    let output = root.join("out");
    let mut cli = OwnedCli(
        Command::new(env!("CARGO_BIN_EXE_carto"))
            .args(["eval", "run"])
            .arg(&selected)
            .arg("--root")
            .arg(root)
            .arg("--runner")
            .arg(&helper)
            .arg("--runner-arg")
            .arg(&launches)
            .arg("--runner-arg")
            .arg(&waiting)
            .arg("--out")
            .arg(&output)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let deadline = Instant::now() + Duration::from_secs(20);
    while !waiting.exists() {
        assert!(
            Instant::now() < deadline,
            "actual first runner did not reach its pending turn"
        );
        assert!(
            cli.0.try_wait().unwrap().is_none(),
            "CLI failed before the transport control"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(unsafe { libc::kill(cli.0.id() as i32, libc::SIGINT) }, 0);
    let deadline = Instant::now() + Duration::from_secs(10);
    let status = loop {
        if let Some(status) = cli.0.try_wait().unwrap() {
            break status;
        }
        assert!(
            Instant::now() < deadline,
            "interrupted suite did not settle"
        );
        std::thread::sleep(Duration::from_millis(10));
    };
    assert!(!status.success());
    assert_eq!(
        std::fs::read_to_string(launches).unwrap().lines().count(),
        1
    );
    let aggregate: serde_json::Value =
        serde_json::from_slice(&std::fs::read(output.join("suite-result.json")).unwrap()).unwrap();
    assert_eq!(aggregate["task_count"], 2);
    assert_eq!(aggregate["failed"], 2);
    let first = output.join("a-first");
    let result: serde_json::Value =
        serde_json::from_slice(&std::fs::read(first.join("result.json")).unwrap()).unwrap();
    assert_eq!(result["qualification"], "unqualified");
    assert_eq!(result["passed"], false);
    assert!(!first.join("runner-done.json").exists());
    let partial: serde_json::Value =
        serde_json::from_slice(&std::fs::read(first.join("partial.json")).unwrap()).unwrap();
    assert_eq!(partial["outcome"], "refused");
    assert_eq!(partial["saved_revision"], 0);
    let unattempted: serde_json::Value =
        serde_json::from_slice(&std::fs::read(output.join("b-unattempted/result.json")).unwrap())
            .unwrap();
    assert_eq!(unattempted["code"], "not_run_after_interrupt");
    assert!(!output.join("b-unattempted/stderr.log").exists());
}
