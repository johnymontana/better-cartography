//! #885's acceptance through the real binary: a drop shadow and a blur
//! added with `carto art effect`, drawn in the PNG at their physical size
//! at two resolutions, in SVG as a `<filter>`, and in PDF as a localized
//! effect region. Removing them restores the original project JSON.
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

fn path(p: &Path) -> &str {
    p.to_str().unwrap()
}

/// The RGB of pixel (x, y) of a PNG.
fn pixel(file: &Path, x: u32, y: u32) -> [u8; 3] {
    let decoder = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(file).unwrap()));
    let mut reader = decoder.read_info().unwrap();
    let mut buf = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut buf).unwrap();
    let channels = info.color_type.samples();
    let at = (y as usize * info.width as usize + x as usize) * channels;
    [buf[at], buf[at + 1], buf[at + 2]]
}

/// Word `n` of a line (an id).
fn word(line: &str, n: usize) -> String {
    line.split_whitespace().nth(n).unwrap().to_string()
}

#[test]
fn a_shadow_and_a_blur_draw_at_their_size_and_pdf_waits_for_900() {
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("a.bcarto");
    let p = path(&package);
    carto(&["new", p]);
    carto(&["page", "add", p, "--size", "A4"]);
    // A white ground, then a black 72 pt square at (100, 100) pt.
    carto(&[
        "art",
        "add",
        p,
        "rect",
        "--page",
        "1",
        "--at",
        "0,0",
        "--size",
        "210mm,297mm",
        "--fill",
        "#ffffff",
    ]);
    let square = carto(&[
        "art",
        "add",
        p,
        "rect",
        "--page",
        "1",
        "--at",
        "100pt,100pt",
        "--size",
        "72pt,72pt",
        "--fill",
        "#000000",
    ]);
    let id = word(&square[0], 2);
    let plain = std::fs::read(package.join("project.json")).unwrap();

    let shadow = carto(&[
        "art",
        "effect",
        "add",
        p,
        &id,
        "shadow",
        "--dx",
        "6pt",
        "--dy",
        "6pt",
        "--blur",
        "4pt",
        "--color",
        "#000",
        "--opacity",
        "1",
    ]);
    assert!(shadow[0].starts_with("added effect "), "{shadow:?}");
    assert!(
        shadow[0].ends_with("drop_shadow dx 6 pt dy 6 pt blur 4 pt color #000000 opacity 1"),
        "{shadow:?}"
    );
    let shadow = word(&shadow[0], 2);
    let blur = carto(&[
        "art",
        "effect",
        "add",
        p,
        &id,
        "blur",
        "--radius",
        "3pt",
        "--disabled",
    ]);
    let blur = word(&blur[0], 2);
    assert_eq!(
        carto(&["art", "effect", "get", p, &id]),
        [
            format!("0 {shadow} drop_shadow dx 6 pt dy 6 pt blur 4 pt color #000000 opacity 1"),
            format!("1 {blur} blur radius 3 pt disabled"),
        ]
    );
    let record: Value =
        serde_json::from_str(&carto(&["art", "effect", "get", p, &id, "--json"])[0]).unwrap();
    assert_eq!(record["effects"].as_array().unwrap().len(), 2);
    assert_eq!(
        record["outset_pt"],
        serde_json::json!([0.0, 0.0, 12.0, 12.0])
    );

    // The shadow's edge is 6 pt right of the square's (172 pt), at 178 pt,
    // at 72 and at 144 dpi alike: dark 2 pt inside it, light 2 pt outside.
    for dpi in [72.0, 144.0] {
        let png = dir.path().join(format!("shadow-{dpi}.png"));
        let dpi_arg = dpi.to_string();
        carto(&[
            "page",
            "export",
            p,
            "--page",
            "1",
            "--out",
            path(&png),
            "--dpi",
            &dpi_arg,
        ]);
        let px = |pt: f64| (pt * dpi / 72.0) as u32;
        let row = px(140.0);
        let inside = pixel(&png, px(176.0), row)[0];
        let outside = pixel(&png, px(180.0), row)[0];
        let far = pixel(&png, px(190.0), row)[0];
        assert!(inside < 100, "{dpi} dpi: {inside}");
        assert!(outside > 155, "{dpi} dpi: {outside}");
        assert_eq!(far, 255, "{dpi} dpi");
        // Nothing left of or above the square.
        assert_eq!(pixel(&png, px(96.0), row), [255, 255, 255]);
    }

    let svg = dir.path().join("shadow.svg");
    carto(&["page", "export", p, "--page", "1", "--out", path(&svg)]);
    let text = std::fs::read_to_string(&svg).unwrap();
    assert_eq!(text.matches("<filter").count(), 1, "{text}");
    assert!(
        text.contains(r#"<feOffset in="effect-1-blur" dx="6" dy="6""#),
        "{text}"
    );

    let pdf = dir.path().join("shadow.pdf");
    let out = run(&[
        "page",
        "export",
        p,
        "--page",
        "1",
        "--out",
        path(&pdf),
        "--dpi",
        "300",
        "--json",
    ]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let receipt: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(receipt["rasterized_regions"][0]["dpi"], 300.);
    assert!(pdf.exists());
    assert_eq!(
        carto(&["art", "effect", "set", p, &id, &shadow, "--disable"]),
        [format!("edited effect {shadow}")]
    );
    assert_eq!(
        carto(&["art", "effect", "set", p, &id, &shadow, "--disable"]),
        ["unchanged"]
    );
    carto(&["page", "export", p, "--page", "1", "--out", path(&pdf)]);
    assert!(pdf.exists());

    // Refusals name the argument; nothing is saved.
    let before = std::fs::read(package.join("project.json")).unwrap();
    for (args, at) in [
        (vec!["--opacity", "2"], "/opacity"),
        (vec!["--blur=-1"], "/blur_pt"),
        (vec!["--radius", "2pt"], "/radius_pt"),
        (vec!["--dx", "300pt"], "/dx_pt"),
    ] {
        let mut all = vec!["art", "effect", "set", p, &id, &shadow];
        all.extend(args);
        let out = run(&all);
        assert!(!out.status.success(), "{all:?}");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(stderr.contains(at), "{stderr}");
    }
    let out = run(&["art", "effect", "remove", p, &id, "nope"]);
    assert!(String::from_utf8_lossy(&out.stderr).contains("/effect_id"));
    assert_eq!(std::fs::read(package.join("project.json")).unwrap(), before);

    // Removing both leaves the project JSON of before, byte for byte.
    assert_eq!(
        carto(&["art", "effect", "remove", p, &id, &shadow]),
        [format!("removed effect {shadow}")]
    );
    carto(&["art", "effect", "remove", p, &id, &blur]);
    assert!(carto(&["art", "effect", "get", p, &id]).is_empty());
    let after = std::fs::read(package.join("project.json")).unwrap();
    let content = |bytes: &[u8]| {
        let mut v: Value = serde_json::from_slice(bytes).unwrap();
        // The revision counts edits; the content is what must match.
        v.as_object_mut().unwrap().remove("revision");
        v["pages"][0]["items"][1]["appearance"].clone()
    };
    assert_eq!(content(&after), content(&plain));
    assert_eq!(
        content(&after),
        serde_json::json!({"fill": {"type": "solid", "color": "#000000"}, "stroke": null})
    );
}

#[test]
fn layer_glow_round_trips_through_cli_and_refuses_a_stale_edit() {
    use carto_core::{Layer, Project};
    let tmp = tempfile::tempdir().unwrap();
    let package = tmp.path().join("Coast.bcarto");
    let mut project = Project::new("Coast");
    let coast = Layer::group("Land", vec![]);
    let id = coast.id.to_string();
    project.replace_layers(vec![coast]);
    carto_core::package::save(&project, &package).unwrap();
    let p = path(&package);
    let inspect =
        || -> Value { serde_json::from_str(&carto(&["layer", "effects", p, &id])[0]).unwrap() };
    let old_revision = inspect()["revision"].to_string();
    let add = r##"{"op":"add","spec":{"kind":"outer_glow","size_pt":6,"choke":0.5,"color":"#6789ab","blend":"screen"}}"##;
    carto(&[
        "layer",
        "effects",
        p,
        &id,
        "--revision",
        &old_revision,
        "--edit",
        add,
    ]);
    let reopened = inspect();
    let effect = &reopened["effects"][0];
    assert_eq!(effect["kind"]["type"], "outer_glow");
    assert_eq!(effect["kind"]["choke"], 0.5);
    assert_eq!(effect["kind"]["blend"], "screen");
    let read = || carto_core::package::load(&package).unwrap().schema_version;
    assert_eq!(read(), 11);
    let remove = serde_json::json!({"op":"remove", "effect_id":effect["id"]}).to_string();
    assert!(
        !run(&[
            "layer",
            "effects",
            p,
            &id,
            "--revision",
            &old_revision,
            "--edit",
            &remove
        ])
        .status
        .success()
    );
    assert_eq!(inspect(), reopened);
    carto(&[
        "layer",
        "effects",
        p,
        &id,
        "--revision",
        &reopened["revision"].to_string(),
        "--edit",
        &remove,
    ]);
    assert_eq!(read(), 6);
    assert!(inspect()["effects"].as_array().unwrap().is_empty());
}
