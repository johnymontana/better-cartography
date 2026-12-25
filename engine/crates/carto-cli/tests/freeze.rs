//! #905 through independent CLI processes and a synthetic, local lake layer.

use serde_json::Value;
use std::process::{Command, Output};

fn run(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_carto"))
        .env("CARTO_JOB_JOURNAL_DIR", "")
        .args(args)
        .output()
        .unwrap()
}

fn carto(args: &[&str]) -> String {
    let out = run(args);
    assert!(
        out.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn freeze_ticket_is_one_use_revision_checked_and_never_edits_the_source() {
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("lakes.bcarto");
    let p = package.to_str().unwrap();
    let lakes = dir.path().join("lakes.geojson");
    std::fs::write(&lakes,r#"{"type":"FeatureCollection","features":[
        {"type":"Feature","properties":{"name":"Visible"},"geometry":{"type":"Polygon","coordinates":[[[-1,-0.1],[0.1,-0.1],[0.1,0.1],[-1,0.1],[-1,-0.1]]]}},
        {"type":"Feature","properties":{"name":"Outside"},"geometry":{"type":"Polygon","coordinates":[[[10,10],[11,10],[11,11],[10,11],[10,10]]]}}
    ]}"#).unwrap();
    carto(&["new", p, "--crs", "EPSG:4326"]);
    carto(&["add", p, lakes.to_str().unwrap()]);
    carto(&["page", "add", p, "--size", "A4"]);
    let added = carto(&[
        "art",
        "add",
        p,
        "frame",
        "--page",
        "1",
        "--at",
        "10mm,10mm",
        "--size",
        "100mm,100mm",
        "--center",
        "0,0",
        "--scale",
        "1000000",
    ]);
    let frame = added.split_whitespace().nth(2).unwrap();
    let project = || std::fs::read_to_string(package.join("project.json")).unwrap();
    let model = carto_core::Project::from_json(&project()).unwrap();
    let carto_core::LayerKind::Vector {
        source:
            carto_core::VectorSource::Table {
                table,
                geometry_column,
                ..
            },
        ..
    } = &model.layers[0].kind
    else {
        panic!()
    };
    let query = format!(
        "SELECT name, ST_AsText(\"{geometry_column}\") AS geometry FROM \"{table}\" ORDER BY name"
    );
    let sql = || {
        carto(&[
            "sql",
            "--db",
            package.join("data.duckdb").to_str().unwrap(),
            &query,
        ])
    };
    let geometry = sql();
    assert!(geometry.contains("Visible"));
    let prepare = || {
        let json = carto(&[
            "freeze",
            "prepare",
            p,
            "--layer",
            "lakes",
            "--frame",
            frame,
            "--hide-original",
            "--json",
        ]);
        let v: Value = serde_json::from_str(&json).unwrap();
        assert_eq!(v["feature_count"], 1, "{json}");
        assert_eq!(v["excluded_features"], 1);
        assert_eq!(v["clipped_features"], 1);
        assert_eq!(v["unavailable"], serde_json::json!([]));
        v["ticket"].as_str().unwrap().to_string()
    };
    let apply = |ticket: &str| run(&["freeze", "apply", p, "--ticket", ticket, "--json"]);
    let before = project();
    let ticket = prepare();
    carto(&["freeze", "cancel", "--ticket", &ticket]);
    assert!(!apply(&ticket).status.success());
    assert_eq!(project(), before);
    let stale = prepare();
    carto(&["art", "set", p, frame, "--scale", "950000"]);
    let changed = project();
    assert!(!apply(&stale).status.success());
    assert_eq!(project(), changed);
    carto(&["freeze", "cancel", "--ticket", &stale]);
    let ticket = prepare();
    let result = apply(&ticket);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let out: Value = serde_json::from_slice(&result.stdout).unwrap();
    let group = out["group"].as_str().unwrap();
    assert!(!apply(&ticket).status.success());
    assert_eq!(sql(), geometry);
    let model = carto_core::Project::from_json(&project()).unwrap();
    let node = model.art(group.parse().unwrap()).unwrap();
    assert!(node.provenance.as_ref().unwrap().bound);
    for format in ["svg", "pdf"] {
        let file = dir.path().join(format!("snapshot.{format}"));
        carto(&[
            "page",
            "export",
            p,
            "--page",
            "1",
            "--out",
            file.to_str().unwrap(),
        ]);
        assert!(file.metadata().unwrap().len() > 100);
    }
}
