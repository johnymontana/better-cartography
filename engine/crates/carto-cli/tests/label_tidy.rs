//! `carto label tidy` as a real binary: one process measures, stages and
//! applies or keeps the repair; nothing is saved unless it is applied.
use serde_json::{Value, json};
use std::{path::Path, process::Command};
fn cli(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_carto"))
        .args(args)
        .env("CARTO_JOB_JOURNAL_DIR", "")
        .output()
        .unwrap()
}
/// A package whose two labels are pinned to one point, as if dragged there.
fn overlapping_package(root: &Path) -> (std::path::PathBuf, String) {
    let source = root.join("labels.geojson");
    std::fs::write(&source,r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{},"geometry":{"type":"Point","coordinates":[10,20]}},{"type":"Feature","properties":{},"geometry":{"type":"Point","coordinates":[20,20]}}]}"#).unwrap();
    let mut session = carto_session::Session::new("CLI labels");
    session.set_crs("EPSG:4326").unwrap();
    let id = session.import_vector(&source, Some("Labels")).unwrap().id;
    let mut style = serde_json::to_value(carto_core::VectorStyle::default_point()).unwrap();
    style["rules"][0]["symbol"]["layers"]
        .as_array_mut()
        .unwrap()
        .push(json!({"type":"label","text":"X","size":12}));
    session.set_style_json(&id, &style.to_string()).unwrap();
    session
        .set_view_extent(carto_session::Bbox::new(0., 0., 100., 75.))
        .unwrap();
    let ids: Vec<_> = session
        .query_table(&id, &carto_session::TableQuery::default())
        .unwrap()
        .rows
        .iter()
        .map(|row| row.feature_id)
        .collect();
    for feature in ids {
        session
            .set_label_override(
                &id,
                feature,
                carto_session::LabelOverride {
                    position: Some([20., 20.]),
                    ..Default::default()
                },
            )
            .unwrap();
    }
    let package = root.join("map.bcarto");
    session.save_package(&package).unwrap();
    (package, id)
}
fn tidy(package: &Path, id: &str, root: &Path, key: &str, decision: &str) -> Value {
    let before = root.join(format!("{key}-before.png"));
    let after = root.join(format!("{key}-after.png"));
    let output = cli(&[
        "label",
        "tidy",
        package.to_str().unwrap(),
        "--operation-id",
        key,
        "--layers",
        id,
        "--before",
        before.to_str().unwrap(),
        "--after",
        after.to_str().unwrap(),
        "--decision",
        decision,
    ]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}
fn list(package: &Path, id: &str) -> Vec<String> {
    let output = cli(&["label", "list", package.to_str().unwrap(), id]);
    assert!(output.status.success());
    String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(str::to_owned)
        .collect()
}
#[test]
fn label_inspect_reads_the_actual_arrangement_without_starting_a_proposal() {
    let root = tempfile::tempdir().unwrap();
    let (package, id) = overlapping_package(root.path());
    let before = std::fs::read(package.join("project.json")).unwrap();
    let output = cli(&[
        "label",
        "inspect",
        package.to_str().unwrap(),
        "--width",
        "640",
        "--height",
        "480",
    ]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: carto_session::LabelPlacementDiagnostics =
        serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report.placement.placed, 2);
    assert_eq!(report.collisions.len(), 1);
    assert!(
        report
            .placement
            .decisions
            .iter()
            .all(|r| r.layer_id.to_string() == id && r.overridden)
    );
    assert_eq!(std::fs::read(package.join("project.json")).unwrap(), before);
}
#[test]
fn label_tidy_preview_decision_writes_before_after_and_saves_nothing() {
    let root = tempfile::tempdir().unwrap();
    let (package, id) = overlapping_package(root.path());
    let original = std::fs::read(package.join("project.json")).unwrap();
    let report = tidy(&package, &id, root.path(), "cli-preview", "preview");
    assert_eq!(report["state"], "proposal_ready", "{report}");
    assert_eq!(report["remaining_collisions"], 0);
    assert_eq!(report["proposal"]["state"], "previewing");
    let before = std::fs::read(root.path().join("cli-preview-before.png")).unwrap();
    let after = std::fs::read(root.path().join("cli-preview-after.png")).unwrap();
    assert!(before.starts_with(b"\x89PNG") && after.starts_with(b"\x89PNG"));
    assert_ne!(before, after);
    assert_eq!(
        std::fs::read(package.join("project.json")).unwrap(),
        original
    );
    let stale = cli(&[
        "label",
        "tidy",
        package.to_str().unwrap(),
        "--operation-id",
        "stale",
        "--layers",
        &id,
        "--before",
        root.path().join("b.png").to_str().unwrap(),
        "--after",
        root.path().join("a.png").to_str().unwrap(),
        "--expected-revision",
        "999999",
    ]);
    assert!(!stale.status.success());
}
#[test]
fn label_tidy_apply_reduces_collisions_and_reopen_keeps_one_override_change() {
    let root = tempfile::tempdir().unwrap();
    let (package, id) = overlapping_package(root.path());
    let pinned = list(&package, &id);
    assert_eq!(pinned.len(), 2);
    let report = tidy(&package, &id, root.path(), "cli-apply", "apply");
    assert_eq!(report["state"], "proposal_ready", "{report}");
    assert_eq!(report["proposal"]["state"], "applied");
    let repaired = list(&package, &id);
    assert_eq!(repaired.len(), 2);
    let changed: Vec<_> = repaired
        .iter()
        .filter(|line| !pinned.contains(line))
        .collect();
    assert_eq!(
        changed.len(),
        1,
        "exactly one label moved or hidden: {repaired:?}"
    );
    // Nothing overlaps any more: a second run reports that truthfully.
    let again = tidy(&package, &id, root.path(), "cli-again", "apply");
    assert_eq!(again["state"], "no_change", "{again}");
    assert!(again["proposal"].is_null());
    assert_eq!(list(&package, &id), repaired);
}
