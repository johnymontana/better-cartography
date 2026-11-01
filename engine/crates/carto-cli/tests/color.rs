//! #854's acceptance through the real binary: a Reflex Blue spot swatch
//! paints a rectangle from `swatch:<id>`, `art set --fill cmyk:…` gives
//! another CMYK, `art get --json` is byte-identical in two fresh processes
//! with the exact values and the ink name, the PNG shows the spot's
//! alternate, and PDF prints the ink as a Separation (#868).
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

#[test]
fn a_spot_and_a_cmyk_fill_survive_save_and_the_png_shows_the_alternate() {
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("a.bcarto");
    let p = path(&package);
    carto(&["new", p]);
    carto(&["page", "add", p, "--size", "A4"]);
    let added = carto(&[
        "color",
        "swatch",
        "add",
        p,
        "--spot",
        "Reflex Blue",
        "--alt",
        "#001489",
    ]);
    let line = &added[0];
    assert!(line.starts_with("added swatch "), "{added:?}");
    assert!(
        line.ends_with("“Reflex Blue” spot “Reflex Blue” 100% global"),
        "{added:?}"
    );
    let swatch = line.split_whitespace().nth(2).unwrap().to_string();
    let listed = carto(&["color", "swatch", "list", p]);
    assert_eq!(
        listed,
        [line.trim_start_matches("added swatch ").to_string()]
    );

    let spot = carto(&[
        "art",
        "add",
        p,
        "rect",
        "--page",
        "1",
        "--at",
        "20mm,20mm",
        "--size",
        "50mm,30mm",
        "--fill",
        &format!("swatch:{swatch}"),
    ]);
    assert!(
        spot[0].ends_with(&format!(
            "fill spot “Reflex Blue” 100% swatch:{swatch} stroke none"
        )),
        "{spot:?}"
    );
    let spot_id = spot[0].split_whitespace().nth(2).unwrap().to_string();
    let navy = carto(&[
        "art",
        "add",
        p,
        "rect",
        "--page",
        "1",
        "--at",
        "100mm,20mm",
        "--size",
        "50mm,30mm",
        "--fill",
        "#c33",
    ]);
    let navy_id = navy[0].split_whitespace().nth(2).unwrap().to_string();
    let set = carto(&["art", "set", p, &navy_id, "--fill", "cmyk:100,72,0,6"]);
    assert!(
        set[0].ends_with("fill cmyk(100,72,0,6) stroke none"),
        "{set:?}"
    );
    let list = carto(&["art", "list", p]);
    assert!(list[0].contains("fill spot “Reflex Blue” 100%"), "{list:?}");
    assert!(list[1].contains("fill cmyk(100,72,0,6)"), "{list:?}");

    // Two fresh processes print the same bytes, with the exact values.
    for id in [&spot_id, &navy_id] {
        let first = run(&["art", "get", p, id, "--json"]);
        let second = run(&["art", "get", p, id, "--json"]);
        assert!(first.status.success());
        assert_eq!(first.stdout, second.stdout, "art get --json is not stable");
    }
    let record: Value =
        serde_json::from_slice(&run(&["art", "get", p, &navy_id, "--json"]).stdout).unwrap();
    let color = &record["node"]["appearance"]["fill"]["color"];
    assert_eq!(color["model"], "cmyk");
    assert_eq!(
        [&color["c"], &color["m"], &color["y"], &color["k"]].map(|v| v.as_f64().unwrap()),
        [100.0, 72.0, 0.0, 6.0]
    );
    let record: Value =
        serde_json::from_slice(&run(&["art", "get", p, &spot_id, "--json"]).stdout).unwrap();
    let fill = &record["node"]["appearance"]["fill"];
    assert_eq!(fill["color"]["name"], "Reflex Blue");
    assert_eq!(fill["color"]["alternate"], "#001489");
    assert_eq!(fill["swatch"], swatch.as_str());

    // The PNG draws the spot's alternate and the naive CMYK conversion.
    let png = dir.path().join("p.png");
    carto(&[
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
    let mm = |v: f64| (v * 72.0 / 25.4).round() as u32;
    assert_eq!(pixel(&png, mm(45.0), mm(35.0)), [0x00, 0x14, 0x89]);
    assert_eq!(pixel(&png, mm(125.0), mm(35.0)), [0, 67, 240]);

    // PDF prints the ink as a Separation and the CMYK in CMYK (#868).
    let pdf = dir.path().join("p.pdf");
    carto(&["page", "export", p, "--page", "1", "--out", path(&pdf)]);
    let bytes = std::fs::read(&pdf).unwrap();
    let has = |needle: &[u8]| bytes.windows(needle.len()).any(|w| w == needle);
    assert!(
        has(b"/Separation /Reflex#20Blue"),
        "no Separation of the ink"
    );
    assert!(has(b"/CS /DeviceCMYK"), "the page blends in CMYK");

    // Editing the swatch repaints the linked rectangle; removing unlinks it.
    let edited = carto(&[
        "color",
        "swatch",
        "set",
        p,
        &swatch,
        "--spot",
        "Reflex Blue",
        "--alt",
        "#001489",
        "--tint",
        "40",
    ]);
    assert!(
        edited[0].contains("spot “Reflex Blue” 40% global"),
        "{edited:?}"
    );
    let got = carto(&["art", "get", p, &spot_id]);
    assert!(
        got[0].contains("fill spot “Reflex Blue” 40% swatch:"),
        "{got:?}"
    );
    carto(&["color", "swatch", "remove", p, &swatch]);
    let got = carto(&["art", "get", p, &spot_id]);
    assert!(
        got[0].contains("fill spot “Reflex Blue” 40% stroke"),
        "{got:?}"
    );
    assert!(carto(&["color", "swatch", "list", p]).is_empty());

    // Bad values are refused with their field.
    let bad = run(&["color", "swatch", "add", p, "--cmyk", "101,0,0,0"]);
    assert!(!bad.status.success());
    assert!(String::from_utf8_lossy(&bad.stderr).contains("c must be"));
}
