//! #866's acceptance through the real binary: two strokes on one path, a
//! 4 pt white one under a 2 pt dark one, give a cased line in the PNG and
//! two stroke elements in that order in the SVG; reorder swaps them,
//! disabling a slot removes it from both exports, an opacity and blend slot
//! exports to SVG and PDF, `art get --json` is stable across processes and
//! a plain fill and stroke keep their pre-#866 JSON.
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

const GROUND: [u8; 3] = [0x33, 0x66, 0x99];

#[test]
fn two_strokes_make_a_cased_line_that_reorders_disables_and_blends() {
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("a.bcarto");
    let p = path(&package);
    carto(&["new", p]);
    carto(&["page", "add", p, "--size", "A4"]);
    // A coloured ground, so the white casing shows.
    let ground = carto(&[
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
        "#336699",
    ]);
    let ground = word(&ground[0], 2);
    let line = carto(&[
        "art",
        "add",
        p,
        "path",
        "--page",
        "1",
        "--svg-d",
        "M20 100 L180 100",
    ]);
    let id = word(&line[0], 2);
    let white = carto(&[
        "art",
        "appearance",
        "add",
        p,
        &id,
        "--stroke",
        "4pt",
        "#fff",
    ]);
    assert!(
        white[0].ends_with("stroke #ffffff 4 pt cap butt join miter solid align center"),
        "{white:?}"
    );
    assert!(white[0].starts_with("added slot "), "{white:?}");
    let white = word(&white[0], 2);
    let dark = carto(&[
        "art",
        "appearance",
        "add",
        p,
        &id,
        "--stroke",
        "2pt",
        "#333",
    ]);
    let dark = word(&dark[0], 2);
    assert_eq!(
        carto(&["art", "appearance", "get", p, &id]),
        [
            format!("0 {white} stroke #ffffff 4 pt cap butt join miter solid align center"),
            format!("1 {dark} stroke #333333 2 pt cap butt join miter solid align center"),
        ]
    );

    // At 72 dpi one pixel is one point: the 2 pt band is y 99–101, the
    // 4 pt band 98–102.
    let png = dir.path().join("cased.png");
    let svg = dir.path().join("cased.svg");
    let export = |out: &Path| {
        let mut args = vec!["page", "export", p, "--page", "1", "--out", path(out)];
        if out.extension().is_some_and(|e| e == "png") {
            args.extend(["--dpi", "72"]);
        }
        carto(&args);
    };
    export(&png);
    assert_eq!(pixel(&png, 100, 100), [0x33, 0x33, 0x33]);
    assert_eq!(pixel(&png, 100, 98), [255, 255, 255]);
    assert_eq!(pixel(&png, 100, 96), GROUND);
    export(&svg);
    let text = std::fs::read_to_string(&svg).unwrap();
    let casing = r##"stroke="#ffffff" stroke-width="4""##;
    let core = r##"stroke="#333333" stroke-width="2""##;
    assert_eq!(text.matches(casing).count(), 1, "{text}");
    assert_eq!(text.matches(core).count(), 1, "{text}");
    assert!(text.find(casing) < text.find(core), "{text}");

    // Reorder puts the dark stroke under the white one.
    assert_eq!(
        carto(&["art", "appearance", "reorder", p, &id, &dark, &white]),
        ["reordered 2 slots"]
    );
    assert_eq!(
        carto(&["art", "appearance", "reorder", p, &id, &dark, &white]),
        ["unchanged"]
    );
    let got = carto(&["art", "appearance", "get", p, &id]);
    assert!(
        got[0].starts_with(&format!("0 {dark} stroke #333333")),
        "{got:?}"
    );
    assert!(
        got[1].starts_with(&format!("1 {white} stroke #ffffff")),
        "{got:?}"
    );
    export(&png);
    assert_eq!(pixel(&png, 100, 100), [255, 255, 255]);
    carto(&["art", "appearance", "reorder", p, &id, &white, &dark]);

    // A disabled slot is kept but drawn nowhere.
    assert_eq!(
        carto(&["art", "appearance", "set", p, &id, &white, "--disable"]),
        [format!("edited slot {white}")]
    );
    assert_eq!(
        carto(&["art", "appearance", "set", p, &id, &white, "--disable"]),
        ["unchanged"]
    );
    let got = carto(&["art", "appearance", "get", p, &id]);
    assert!(got[0].ends_with(" disabled"), "{got:?}");
    export(&png);
    assert_eq!(pixel(&png, 100, 98), GROUND);
    assert_eq!(pixel(&png, 100, 100), [0x33, 0x33, 0x33]);
    export(&svg);
    let text = std::fs::read_to_string(&svg).unwrap();
    assert!(!text.contains(r##"stroke="#ffffff""##), "{text}");
    assert_eq!(text.matches(core).count(), 1, "{text}");
    carto(&["art", "appearance", "set", p, &id, &white, "--enable"]);

    // An opacity and blend slot is a transparency group in SVG and PDF.
    carto(&[
        "art",
        "appearance",
        "set",
        p,
        &id,
        &dark,
        "--opacity",
        "0.5",
        "--blend",
        "multiply",
    ]);
    let got = carto(&["art", "appearance", "get", p, &id]);
    assert!(got[1].ends_with(" opacity 0.5 blend multiply"), "{got:?}");
    export(&svg);
    let text = std::fs::read_to_string(&svg).unwrap();
    assert!(text.contains(r#"opacity="0.5""#), "{text}");
    assert!(text.contains("mix-blend-mode:multiply"), "{text}");
    let pdf = dir.path().join("cased.pdf");
    carto(&["page", "export", p, "--page", "1", "--out", path(&pdf)]);
    let bytes = std::fs::read(&pdf).unwrap();
    let has = |needle: &[u8]| bytes.windows(needle.len()).any(|w| w == needle);
    assert!(has(b"/BM /Multiply"), "the PDF lost the blend mode");
    assert!(has(b"/ca 0.5"), "the PDF lost the opacity");

    // Refusals name the argument; nothing is saved.
    let before = std::fs::read(package.join("project.json")).unwrap();
    for (args, at) in [
        (vec!["--opacity", "2"], "/opacity"),
        (vec!["--align", "inside"], "/align"),
        (vec!["--width=-1"], "/width_pt"),
    ] {
        let mut all = vec!["art", "appearance", "set", p, &id, &dark];
        all.extend(args);
        let out = run(&all);
        assert!(!out.status.success(), "{all:?}");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(stderr.contains(at), "{stderr}");
    }
    let out = run(&["art", "appearance", "remove", p, &id, "nope"]);
    assert!(String::from_utf8_lossy(&out.stderr).contains("/slot_id"));
    let out = run(&["art", "appearance", "reorder", p, &id, &dark]);
    assert!(String::from_utf8_lossy(&out.stderr).contains("/slot_ids"));
    assert_eq!(std::fs::read(package.join("project.json")).unwrap(), before);

    // Two fresh processes print the same bytes.
    let first = run(&["art", "get", p, &id, "--json"]);
    let second = run(&["art", "get", p, &id, "--json"]);
    assert!(first.status.success());
    assert_eq!(first.stdout, second.stdout, "art get --json is not stable");
    let record: Value = serde_json::from_slice(&first.stdout).unwrap();
    assert_eq!(
        record["node"]["appearance"]["slots"]
            .as_array()
            .unwrap()
            .len(),
        2
    );

    // Removing both slots leaves the line bare.
    assert_eq!(
        carto(&["art", "appearance", "remove", p, &id, &white]),
        [format!("removed slot {white}")]
    );
    carto(&["art", "appearance", "remove", p, &id, &dark]);
    assert!(carto(&["art", "appearance", "get", p, &id]).is_empty());

    // A plain fill and stroke keep their pre-#866 form.
    carto(&[
        "art",
        "set",
        p,
        &ground,
        "--stroke",
        "#000",
        "--stroke-width",
        "1pt",
    ]);
    let record: Value =
        serde_json::from_slice(&run(&["art", "get", p, &ground, "--json"]).stdout).unwrap();
    let appearance = record["node"]["appearance"].as_object().unwrap();
    assert_eq!(
        appearance.keys().collect::<Vec<_>>(),
        ["fill", "stroke"],
        "{appearance:?}"
    );
    assert_eq!(appearance["fill"]["color"], "#336699");
    assert_eq!(appearance["stroke"]["width_pt"], 1.0);
    let got = carto(&["art", "appearance", "get", p, &ground, "--json"]);
    let got: Value = serde_json::from_str(&got[0]).unwrap();
    assert_eq!(
        got["slots"][0]["id"],
        "00000000-0000-4000-8000-000000000001"
    );
    assert_eq!(
        got["slots"][1]["id"],
        "00000000-0000-4000-8000-000000000002"
    );
}

#[test]
fn a_dashed_cased_line_keeps_every_slot_width_through_a_scale() {
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("a.bcarto");
    let p = path(&package);
    carto(&["new", p]);
    carto(&["page", "add", p, "--size", "A4"]);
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
        "#336699",
    ]);
    let line = carto(&[
        "art",
        "add",
        p,
        "path",
        "--page",
        "1",
        "--svg-d",
        "M20 100 L180 100",
        "--stroke",
        "#ffffff",
        "--stroke-width",
        "4",
    ]);
    let id = word(&line[0], 2);
    let core = carto(&[
        "art",
        "appearance",
        "add",
        p,
        &id,
        "--stroke",
        "2pt",
        "#333",
        "--dash",
        "6,2",
    ]);
    assert!(
        core[0].ends_with("stroke #333333 2 pt cap butt join miter dash 6,2 align center"),
        "{core:?}"
    );
    let core = word(&core[0], 2);
    carto(&[
        "art",
        "scale",
        p,
        &id,
        "--factor",
        "2",
        "--keep-stroke-width",
        "--origin",
        "0,0",
    ]);
    let got = carto(&["art", "appearance", "get", p, &id]);
    assert!(got[0].contains(" stroke #ffffff 2 pt "), "{got:?}");
    assert!(
        got[1].ends_with("stroke #333333 1 pt cap butt join miter dash 3,1 align center"),
        "{got:?}"
    );
    // At 72 dpi one point is one pixel: the line now runs from x = 40 at
    // y = 200, its casing still 4 pt (y 198–202), its core 2 pt (y 199–201)
    // dashed 6 on, 2 off on the page.
    let png = dir.path().join("scaled.png");
    carto(&[
        "page",
        "export",
        p,
        "--page",
        "1",
        "--dpi",
        "72",
        "--out",
        path(&png),
    ]);
    assert_eq!(pixel(&png, 42, 200), [0x33, 0x33, 0x33]);
    assert_eq!(pixel(&png, 46, 200), [255, 255, 255]);
    assert_eq!(pixel(&png, 50, 200), [0x33, 0x33, 0x33]);
    assert_eq!(pixel(&png, 42, 198), [255, 255, 255]);
    assert_eq!(pixel(&png, 42, 196), GROUND);
    assert_eq!(
        carto(&["art", "appearance", "set", p, &id, &core, "--solid"]),
        [format!("edited slot {core}")]
    );
}

#[test]
fn detailed_stroke_contours_match_in_png_svg_and_pdf() {
    use carto_testkit::golden::{Image, read_png};
    use resvg::{tiny_skia, usvg};
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("Taper.bcarto");
    let p = path(&package);
    carto(&["new", p]);
    carto(&["page", "add", p, "--size", "A4"]);
    let curve = word(
        &carto(&[
            "art",
            "add",
            p,
            "path",
            "--page",
            "1",
            "--svg-d",
            "M300 700 C350 600 450 800 500 700",
        ])[0],
        2,
    );
    let slot = word(
        &carto(&[
            "art",
            "appearance",
            "add",
            p,
            &curve,
            "--stroke",
            "0pt",
            "#113399",
            "--width-profile",
            "[[0,0],[0.5,6],[1,0]]",
        ])[0],
        2,
    );
    carto(&[
        "art",
        "appearance",
        "set",
        p,
        &curve,
        &slot,
        "--markers",
        r#"{"end":{"shape":"triangle","size_pt":10}}"#,
    ]);
    let rect = word(
        &carto(&[
            "art",
            "add",
            p,
            "rect",
            "--page",
            "1",
            "--at",
            "20pt,20pt",
            "--size",
            "20mm,20mm",
        ])[0],
        2,
    );
    carto(&[
        "art",
        "appearance",
        "add",
        p,
        &rect,
        "--stroke",
        "4pt",
        "#113399",
        "--align",
        "inside",
    ]);
    let png = dir.path().join("detail.png");
    let svg = dir.path().join("detail.svg");
    let pdf = dir.path().join("detail.pdf");
    carto(&[
        "page",
        "export",
        p,
        "--page",
        "1",
        "--out",
        path(&png),
        "--dpi",
        "144",
    ]);
    for output in [&svg, &pdf] {
        carto(&["page", "export", p, "--page", "1", "--out", path(output)]);
    }
    let reference = read_png(&png).unwrap();
    let ink = |img: &Image, x: usize, y: usize| {
        let i = (y * img.width as usize + x) * 4;
        img.rgba[i + 2].saturating_sub(img.rgba[i])
    };
    let blue = |img: &Image, x, y| ink(img, x, y) > 50;
    // Sample on either side of the 4 pt inside band and on the S-curve center.
    assert!(!blue(&reference, 38, 96) && blue(&reference, 42, 96) && !blue(&reference, 50, 96));
    assert!(blue(&reference, 800, 1400));
    // A clearly blue pixel must have detectable ink within one pixel in the
    // other backend. A taper can be subpixel wide: identical outlines can
    // differ in coverage intensity along the same pixel. Also bound the
    // integrated ink, so a backdrop of faint blue cannot satisfy the check.
    let compare = |other: &Image| {
        assert_eq!(
            (other.width, other.height),
            (reference.width, reference.height)
        );
        let amount = |img: &Image| -> i64 {
            img.rgba
                .chunks_exact(4)
                .map(|p| i64::from(p[2].saturating_sub(p[0])))
                .sum()
        };
        let expected = amount(&reference);
        assert!((amount(other) - expected).abs() * 100 < 3 * expected);
        for (a, b) in [(&reference, other), (other, &reference)] {
            let mut blue_pixels = 0;
            for y in 1..a.height as usize - 1 {
                for x in 1..a.width as usize - 1 {
                    if blue(a, x, y) {
                        blue_pixels += 1;
                        assert!(
                            (y - 1..=y + 1).any(|j| (x - 1..=x + 1).any(|i| ink(b, i, j) > 8)),
                            "missing ink at {x},{y}"
                        );
                    }
                }
            }
            assert!(
                blue_pixels > 4000,
                "expected both contours, got {blue_pixels} ink pixels"
            );
        }
    };
    let tree =
        usvg::Tree::from_data(&std::fs::read(&svg).unwrap(), &usvg::Options::default()).unwrap();
    let mut surface = tiny_skia::Pixmap::new(reference.width, reference.height).unwrap();
    surface.fill(tiny_skia::Color::WHITE);
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(1.5, 1.5),
        &mut surface.as_mut(),
    );
    compare(&Image {
        width: surface.width(),
        height: surface.height(),
        rgba: surface.take(),
    });
    if Command::new("pdftoppm").arg("-v").output().is_ok() {
        let prefix = dir.path().join("poppler");
        let status = Command::new("pdftoppm")
            .args(["-png", "-singlefile", "-r", "144"])
            .arg(pdf)
            .arg(&prefix)
            .status()
            .unwrap();
        assert!(status.success());
        compare(&read_png(&prefix.with_extension("png")).unwrap());
    } else {
        eprintln!("skipped independent PDF raster comparison: pdftoppm unavailable");
    }
}

#[test]
fn gradient_handles_round_trip_through_revision_bound_cli_edits() {
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("gradient.bcarto");
    let p = path(&package);
    carto(&["new", p]);
    carto(&["page", "add", p, "--size", "A4"]);
    let rect = carto(&[
        "art",
        "add",
        p,
        "rect",
        "--page",
        "1",
        "--at",
        "10pt,20pt",
        "--size",
        "80pt,40pt",
        "--fill",
        "#fff",
    ]);
    let art = word(&rect[0], 2);
    let inspect = || -> Value {
        serde_json::from_str(&carto(&["art", "appearance", "get", p, &art, "--json"])[0]).unwrap()
    };
    let document =
        || -> Value { serde_json::from_str(&carto(&["describe", p, "--json"])[0]).unwrap() };
    let id = inspect()["slots"][0]["id"].as_str().unwrap().to_string();
    let revision = document()["revision"].as_u64().unwrap();
    let set = serde_json::json!({"action":"set","slot_id":id,"patch":{"surface":{
        "type":"gradient","shape":"linear","units":"object","start":[0,0.5],"end":[1,0.5],
        "stops":[{"offset":0,"color":"#d9eef0"},{"offset":1,"color":"#266578"}]
    }}})
    .to_string();
    let apply = |revision: u64, edit: &str| {
        run(&[
            "art",
            "appearance",
            "edit",
            p,
            &art,
            "--expected-revision",
            &revision.to_string(),
            "--edit-json",
            edit,
        ])
    };
    let first = apply(revision, &set);
    assert!(
        first.status.success(),
        "{}",
        String::from_utf8_lossy(&first.stderr)
    );
    let original = inspect();
    assert_eq!(
        original["gradient_handles"][0]["end_pt"],
        serde_json::json!([90.0, 40.0])
    );
    let moved =
        serde_json::json!({"action":"move_handle","slot_id":id,"handle":"end","page_pt":[50,50]})
            .to_string();
    assert!(!apply(revision, &moved).status.success());
    assert_eq!(original, inspect());
    assert!(apply(revision + 1, &moved).status.success());
    carto(&[
        "art",
        "appearance",
        "add",
        p,
        &art,
        "--stroke",
        "2pt",
        "#333",
    ]);
    let final_record = inspect();
    assert_eq!(
        final_record["slots"][0]["paint"]["end"],
        serde_json::json!([0.5, 0.75])
    );
    assert_eq!(final_record["slots"][1]["kind"]["width_pt"], 2.0);
    assert_eq!(document()["schema_version"], 13);
}
