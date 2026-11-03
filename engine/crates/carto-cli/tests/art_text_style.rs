//! #867's acceptance through the real binary: two titles in "Heading", one
//! set to 48 pt by hand; `carto art text-style set Heading --size 60pt`
//! reflows the other (its layout grows) and keeps the override; a range
//! across a combining mark is refused and changes nothing; the page
//! exports.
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

fn json(args: &[&str]) -> Value {
    serde_json::from_str(&carto(args).join("\n")).unwrap()
}

fn path(p: &Path) -> &str {
    p.to_str().unwrap()
}

#[test]
fn editing_a_style_reflows_its_titles_and_keeps_a_local_override() {
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("a.bcarto");
    let p = path(&package);
    carto(&["new", p]);
    carto(&["page", "add", p, "--size", "A4"]);
    let add = |text: &str, at: &str| {
        json(&[
            "art",
            "add",
            p,
            "text",
            "--page",
            "1",
            "--at",
            at,
            "--text",
            text,
            "--font",
            "Helvetica",
            "--size",
            "24pt",
            "--json",
        ])["node"]["id"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let a = add("Larkspur Range", "20mm,40mm");
    let b = add("Pinnacle Peak", "20mm,90mm");
    let added = carto(&[
        "art",
        "text-style",
        "add",
        p,
        "--name",
        "Heading",
        "--size",
        "36pt",
    ]);
    assert!(
        added[0].starts_with("added text style ")
            && added[0].contains("“Heading” paragraph size 36 pt"),
        "{added:?}"
    );
    assert_eq!(
        carto(&["art", "text-style", "apply", p, &a, "Heading"]),
        ["text “Larkspur Range” style “Heading” size 36 pt"]
    );
    carto(&["art", "text-style", "apply", p, &b, "heading"]);
    carto(&["art", "set", p, &b, "--font-size", "48pt"]);
    let layout = |art: &str| json(&["art", "get", p, art, "--layout", "--json"]);
    let width = |l: &Value| {
        let b = &l["page_bounds_pt"];
        b[2].as_f64().unwrap() - b[0].as_f64().unwrap()
    };
    let (a36, b48) = (layout(&a), layout(&b));
    assert_eq!(
        carto(&["art", "text-style", "set", p, "Heading", "--size", "60pt"]),
        ["edited text style “Heading”"]
    );
    let (a60, b_after) = (layout(&a), layout(&b));
    assert_eq!(a60["line_count"], 1);
    if a60["substituted"] == false {
        assert!(width(&a60) > width(&a36) * 1.5, "{a36} {a60}");
    }
    assert_eq!(width(&b_after), width(&b48), "the override holds");
    let record = json(&["art", "get", p, &b, "--json"]);
    assert_eq!(record["node"]["kind"]["font"]["size_pt"], 48.0);
    assert_eq!(record["overrides"], serde_json::json!(["size_pt"]));
    assert_eq!(record["paragraph_style"]["name"], "Heading");
    let list = carto(&["art", "text-style", "list", p]);
    assert!(
        list[0].ends_with("“Heading” paragraph size 60 pt texts 2 runs 0"),
        "{list:?}"
    );
    // The same size again is unchanged.
    assert_eq!(
        carto(&["art", "text-style", "set", p, "Heading", "--size", "60pt"]),
        ["unchanged"]
    );

    // A range across a combining mark: refused, never rounded.
    let accent = add("e\u{301}tude", "20mm,140mm");
    let before = std::fs::read_to_string(package.join("project.json")).unwrap();
    let refused = run(&[
        "art",
        "text-style",
        "range",
        p,
        &accent,
        "--range",
        "0,1",
        "--italic",
    ]);
    assert!(!refused.status.success());
    let stderr = String::from_utf8_lossy(&refused.stderr);
    assert!(stderr.contains("use 0 or 3"), "{stderr}");
    assert_eq!(
        std::fs::read_to_string(package.join("project.json")).unwrap(),
        before
    );
    assert_eq!(
        carto(&[
            "art",
            "text-style",
            "range",
            p,
            &accent,
            "--range",
            "0,3",
            "--italic"
        ]),
        ["text “e\u{301}tude” style none size 24 pt runs 1"]
    );

    // A character style on a range, reset and removal.
    carto(&[
        "art",
        "text-style",
        "add",
        p,
        "--name",
        "Emphasis",
        "--character",
        "--italic",
        "--fill",
        "#cc3333",
    ]);
    assert_eq!(
        carto(&[
            "art",
            "text-style",
            "apply",
            p,
            &a,
            "Emphasis",
            "--range",
            "9,14"
        ]),
        ["text “Larkspur Range” style “Heading” size 60 pt runs 1"]
    );
    assert_eq!(
        carto(&["art", "text-style", "reset", p, &b, "size"]),
        ["text “Pinnacle Peak” style “Heading” size 60 pt"]
    );
    carto(&["art", "text-style", "remove", p, "Heading"]);
    let record = json(&["art", "get", p, &b, "--json"]);
    assert_eq!(record["node"]["kind"]["font"]["size_pt"], 60.0, "kept");
    assert!(record.get("paragraph_style").is_none());
    let png = dir.path().join("page.png");
    let wrote = carto(&[
        "page",
        "export",
        p,
        "--page",
        "1",
        "--out",
        path(&png),
        "--dpi",
        "72",
    ]);
    assert!(wrote[0].starts_with("wrote "), "{wrote:?}");
}

#[test]
fn typography_range_json_matches_reopened_effective_style_and_override() {
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("Typography.bcarto");
    let p = path(&package);
    carto(&["new", p]);
    carto(&["page", "add", p, "--size", "A4"]);
    let created = json(&[
        "art",
        "add",
        p,
        "text",
        "--page",
        "1",
        "--at",
        "20mm,30mm",
        "--text",
        "Northern Peaks",
        "--font",
        "Helvetica",
        "--size",
        "32pt",
        "--json",
    ]);
    let art = created["node"]["id"].as_str().unwrap();
    carto(&[
        "art",
        "text-style",
        "add",
        p,
        "--name",
        "Heading",
        "--character",
        "--size",
        "52pt",
    ]);
    carto(&[
        "art",
        "text-style",
        "range",
        p,
        art,
        "--range",
        "9,14",
        "--size",
        "60pt",
    ]);
    carto(&[
        "art",
        "text-style",
        "apply",
        p,
        art,
        "Heading",
        "--range",
        "9,14",
        "--keep-overrides",
    ]);
    let read =
        |range| json(&["art", "get", p, art, "--range", range, "--json"])["selection"].clone();
    assert_eq!(read("9,14")["common"]["size_pt"], 60.0);
    assert_eq!(read("0,14")["mixed"], serde_json::json!(["size_pt"]));
    assert_eq!(read("9,9")["range"], serde_json::json!([9, 10]));
    assert!(
        !run(&[
            "art",
            "text-style",
            "remove",
            p,
            "Heading",
            "--only-if-unused"
        ])
        .status
        .success()
    );
    carto(&[
        "art",
        "text-style",
        "reset",
        p,
        art,
        "size_pt",
        "--range",
        "9,14",
    ]);
    assert_eq!(read("9,14")["common"]["size_pt"], 52.0);
    assert_eq!(read("0,9")["common"]["size_pt"], 32.0);
}
