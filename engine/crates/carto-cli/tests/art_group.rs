//! #855's engine acceptance through the real binary: `carto art group`,
//! `carto art set --lock`, a refused `carto art move` naming the locked
//! group, `carto art reparent` and `carto art ungroup`, with nothing moving
//! on the page and refused edits leaving `project.json` byte-identical.
use std::path::Path;
use std::process::Command;

use serde_json::Value;

fn run(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_carto"))
        .env("CARTO_JOB_JOURNAL_DIR", "")
        .args(args)
        .output()
        .unwrap()
}

fn carto(args: &[&str]) -> Vec<String> {
    let output = run(args);
    assert!(
        output.status.success(),
        "carto {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(str::to_owned)
        .collect()
}

fn json_of(args: &[&str]) -> Value {
    let lines = carto(args);
    assert_eq!(lines.len(), 1, "{lines:?}");
    serde_json::from_str(&lines[0]).unwrap_or_else(|e| panic!("{}: {e}", lines[0]))
}

fn project_json(package: &str) -> String {
    std::fs::read_to_string(Path::new(package).join("project.json")).unwrap()
}

/// `project.json`'s pages, the part artwork edits change.
fn pages(package: &str) -> Value {
    let project: Value = serde_json::from_str(&project_json(package)).unwrap();
    project["pages"].clone()
}

/// The refusal `carto` prints for `args`, with `project.json` unchanged.
fn refused(package: &str, args: &[&str]) -> String {
    let before = project_json(package);
    let output = run(args);
    assert!(!output.status.success(), "carto {args:?} succeeded");
    assert_eq!(
        project_json(package),
        before,
        "carto {args:?} changed the package"
    );
    String::from_utf8_lossy(&output.stderr).into_owned()
}

#[test]
fn group_lock_refuse_reparent_and_ungroup_through_the_cli() {
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("a.bcarto");
    let p = package.to_str().unwrap();
    carto(&["new", p]);
    carto(&["page", "add", p, "--size", "A4"]);
    let add = |at: &str| {
        let r = json_of(&[
            "art",
            "add",
            p,
            "rect",
            "--page",
            "1",
            "--at",
            at,
            "--size",
            "30mm,20mm",
            "--fill",
            "#c33",
            "--json",
        ]);
        r["node"]["id"].as_str().unwrap().to_string()
    };
    let ids = [add("20mm,20mm"), add("60mm,30mm"), add("100mm,40mm")];
    let flat = pages(p);
    let bounds = |id: &str| json_of(&["art", "get", p, id, "--json"])["bounds_pt"].clone();
    let before = [bounds(&ids[0]), bounds(&ids[1])];

    // Group the first two: one group at the bottom, nothing moved.
    let group = json_of(&["art", "group", p, &ids[0], &ids[1], "--json"]);
    let gid = group["node"]["id"].as_str().unwrap().to_string();
    assert_eq!(group["node"]["name"], "Group 1");
    assert_eq!(group["index"], 0);
    assert_eq!([bounds(&ids[0]), bounds(&ids[1])], before);
    let list = carto(&["art", "list", p]);
    assert_eq!(list.len(), 4, "{list:?}");
    assert!(
        list[0].contains("group “Group 1”") && list[0].contains("children 2"),
        "{list:?}"
    );
    assert!(list[1].ends_with(&format!(" in {gid}")), "{list:?}");

    // Locked, the group and what is in it refuse a move, naming the group.
    carto(&["art", "set", p, &gid, "--lock"]);
    for id in [&gid, &ids[0]] {
        let error = refused(p, &["art", "move", p, id, "--by", "10mm,0"]);
        assert!(error.contains("artwork “Group 1” is locked"), "{error}");
    }
    let error = refused(p, &["art", "ungroup", p, &gid]);
    assert!(error.contains("artwork “Group 1” is locked"), "{error}");
    carto(&["art", "set", p, &gid, "--unlock"]);

    // A cycle and a non-group destination are refused.
    let error = refused(p, &["art", "reparent", p, &gid, "--into", &gid]);
    assert!(error.contains("cannot go into itself"), "{error}");
    let error = refused(p, &["art", "reparent", p, &ids[2], "--into", &ids[0]]);
    assert!(error.contains("not a group"), "{error}");

    // Into the group and out again: in place on the page.
    let third = bounds(&ids[2]);
    let moved = json_of(&[
        "art",
        "reparent",
        p,
        &ids[2],
        "--into",
        &gid,
        "--position",
        "1",
        "--json",
    ]);
    assert_eq!(
        (moved["parent_id"].as_str(), moved["index"].as_u64()),
        (Some(gid.as_str()), Some(0))
    );
    assert_eq!(moved["bounds_pt"], third);
    let out = carto(&["art", "reparent", p, &ids[2]]);
    assert!(out[0].starts_with("moved 1.2 "), "{out:?}");

    // Ungroup: the children back in the group's place; the page is as it
    // was before grouping, byte for byte.
    let ungrouped = carto(&["art", "ungroup", p, &gid]);
    assert_eq!(ungrouped.len(), 2, "{ungrouped:?}");
    assert_eq!(pages(p), flat);
}
