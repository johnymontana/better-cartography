//! #862's acceptance through the real binary: `carto fonts report --json`
//! on a package whose title asks for "Aventa Next" lists it as substituted
//! with its object id; `carto page export --fonts outline` writes a PDF
//! with no font (`pdffonts` lists none, where poppler is installed) and
//! leaves the text editable; `--fonts refuse` writes nothing;
//! `carto fonts replace --preview` changes nothing and `carto art outline`
//! hides the text under its outlines.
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

fn path(p: &Path) -> &str {
    p.to_str().unwrap()
}

#[test]
fn the_report_names_the_substituted_title_and_outlining_leaves_no_font() {
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("a.bcarto");
    let p = path(&package);
    carto(&["new", p]);
    carto(&["page", "add", p, "--size", "A4"]);
    let title = json_of(&[
        "art",
        "add",
        p,
        "text",
        "--page",
        "1",
        "--at",
        "30mm,25mm",
        "--text",
        "Larkspur Range",
        "--font",
        "Aventa Next",
        "--size",
        "36pt",
        "--json",
    ]);
    let title = title["node"]["id"].as_str().unwrap().to_string();
    let report = json_of(&["fonts", "report", p, "--json"]);
    let aventa = &report["fonts"][0];
    assert_eq!(aventa["requested"]["family"], "Aventa Next");
    assert_eq!(aventa["status"], "substituted");
    assert_eq!(aventa["objects"][0], title.as_str());
    let lines = carto(&["fonts", "report", p]);
    assert!(
        lines[0].starts_with("substituted “Aventa Next” 400 in 1 text(s): set in “"),
        "{lines:?}"
    );
    assert_eq!(lines[1], format!("  {title}"));

    // Refused under `refuse`: nothing is written.
    let pdf = dir.path().join("p.pdf");
    let refused = run(&[
        "page",
        "export",
        p,
        "--page",
        "1",
        "--fonts",
        "refuse",
        "--out",
        path(&pdf),
    ]);
    assert!(!refused.status.success());
    assert!(
        String::from_utf8_lossy(&refused.stderr).contains("“Aventa Next” is not installed"),
        "{}",
        String::from_utf8_lossy(&refused.stderr)
    );
    assert!(!pdf.exists());
    // PDF only.
    let png = dir.path().join("p.png");
    assert!(
        !run(&[
            "page",
            "export",
            p,
            "--page",
            "1",
            "--fonts",
            "outline",
            "--out",
            path(&png)
        ])
        .status
        .success()
    );

    let before = json_of(&["art", "get", p, &title, "--json"]);
    carto(&[
        "page",
        "export",
        p,
        "--page",
        "1",
        "--fonts",
        "outline",
        "--out",
        path(&pdf),
    ]);
    let bytes = std::fs::read(&pdf).unwrap();
    assert!(!String::from_utf8_lossy(&bytes).contains("/FontFile"));
    match Command::new("pdffonts").arg(&pdf).output() {
        Ok(out) => {
            let listed = String::from_utf8(out.stdout).unwrap();
            assert_eq!(listed.lines().count(), 2, "only the header: {listed}");
        }
        Err(_) => eprintln!(
            "skipped pdffonts in the_report_names_the_substituted_title_and_outlining_leaves_no_font: no poppler/qpdf"
        ),
    }
    match Command::new("pdftotext").arg(&pdf).arg("-").output() {
        Ok(out) => {
            let text = String::from_utf8_lossy(&out.stdout);
            assert!(
                !text.contains("Larkspur"),
                "outlined text is not text: {text}"
            );
            assert!(text.trim().is_empty(), "{text}");
        }
        Err(_) => eprintln!(
            "skipped pdftotext in the_report_names_the_substituted_title_and_outlining_leaves_no_font: no poppler"
        ),
    }
    // The project's text is unchanged and editable.
    assert_eq!(json_of(&["art", "get", p, &title, "--json"]), before);

    // A preview changes nothing.
    let preview = json_of(&[
        "fonts",
        "replace",
        p,
        "--from",
        "Aventa Next",
        "--to",
        "Georgia",
        "--preview",
        "--json",
    ]);
    assert_eq!(preview["committed"], false);
    assert_eq!(preview["texts"][0]["art_id"], title.as_str());
    assert_eq!(json_of(&["art", "get", p, &title, "--json"]), before);

    // Outlining hides the text under one compound path above it.
    let outlined = json_of(&["art", "outline", p, &title, "--json"]);
    let outline = outlined["outlined"][0]["outline_id"]
        .as_str()
        .unwrap()
        .to_string();
    let list = json_of(&["art", "list", p, "--json"]);
    assert_eq!(list[0]["node"]["id"], title.as_str());
    assert_eq!(list[0]["node"]["visible"], false);
    assert_eq!(list[1]["node"]["id"], outline.as_str());
    assert_eq!(list[1]["node"]["kind"]["type"], "path");
    let report = json_of(&["fonts", "report", p, "--json"]);
    assert_eq!(report["text_count"], 0);
}
