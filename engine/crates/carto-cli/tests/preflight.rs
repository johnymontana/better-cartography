use serde_json::Value;
use std::{path::Path, process::Command};

#[test]
fn preflight_cli_reads_the_broken_fixture_without_changing_it() {
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("broken.bcarto");
    let script =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../testdata/preflight/fixture.py");
    assert!(
        Command::new("python3")
            .arg(script)
            .arg(&package)
            .status()
            .unwrap()
            .success()
    );
    let before = std::fs::read(package.join("project.json")).unwrap();
    for options in [
        vec![],
        vec!["--output-intent", "asset:test-rgb-press.icc", "--page", "1"],
    ] {
        let out = Command::new(env!("CARGO_BIN_EXE_carto"))
            .arg("preflight")
            .arg(&package)
            .args(["--profile", "pdfx4", "--json"])
            .args(options)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let report: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(report["revision"], 17);
        assert_eq!(report["findings"].as_array().unwrap().len(), 7, "{report}");
    }
    assert_eq!(std::fs::read(package.join("project.json")).unwrap(), before);
}
