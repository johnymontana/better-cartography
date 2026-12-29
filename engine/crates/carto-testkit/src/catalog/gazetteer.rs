//! Shared host-boundary fixtures. Never change the current process's
//! account root in a parallel test, or write into the developer's library.
use serde_json::{Value, json};
use std::path::Path;

pub fn extracts() -> Vec<Value> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../testdata/gazetteer");
    [
        ("gnis", "gnis"),
        ("geonames", "geonames"),
        ("geonames_aliases", "aliases"),
    ]
    .into_iter()
    .map(|(format, file)| {
        json!({
            "path": dir.join(format!("{file}.txt")),
            "format": format,
            "edition": "2026-11-02",
        })
    })
    .collect()
}

pub fn isolated(root: &Path, run: impl FnOnce()) {
    const CHILD: &str = "CARTO_GAZETTEER_TEST_PROCESS";
    let thread = std::thread::current();
    let name = thread.name().expect("named test");
    if std::env::var(CHILD).as_deref() == Ok(name) {
        return run();
    }
    let result = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", name])
        .env(CHILD, name)
        .env("CARTO_CONFIG_DIR", root)
        .output()
        .unwrap();
    assert!(
        result.status.success() && String::from_utf8_lossy(&result.stdout).contains("1 passed"),
        "{} {}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
}
