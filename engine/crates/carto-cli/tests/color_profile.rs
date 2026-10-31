//! #860's acceptance through the real binary: an ICC profile added with
//! `carto asset add` is assigned (the swatch keeps its values, the PNG
//! shows the ICC colour), a preview of a conversion changes nothing, the
//! conversion rewrites the swatch and its linked fill, and a missing or
//! wrong profile is refused at `--to`. The profile is macOS's Generic CMYK
//! Profile, copied at run time; the test skips, and passes, without it.
use std::path::Path;
use std::process::Command;

use serde_json::Value;

const GENERIC_CMYK: &str = "/System/Library/ColorSync/Profiles/Generic CMYK Profile.icc";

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

fn near(a: [u8; 3], b: [u8; 3]) -> bool {
    a.iter().zip(b).all(|(x, y)| x.abs_diff(y) <= 1)
}

fn swatch_json(p: &str) -> Value {
    let out = run(&["color", "swatch", "list", p, "--json"]);
    serde_json::from_slice::<Value>(&out.stdout).unwrap()[0]["value"].clone()
}

#[test]
fn assign_keeps_and_convert_rewrites_the_swatch_through_the_cli() {
    let Ok(icc) = std::fs::read(GENERIC_CMYK) else {
        eprintln!("skipped: no {GENERIC_CMYK}");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    for name in ["press-a.icc", "press-b.icc"] {
        std::fs::write(dir.path().join(name), &icc).unwrap();
    }
    std::fs::write(dir.path().join("junk.icc"), b"not a profile").unwrap();
    let package = dir.path().join("a.bcarto");
    let p = path(&package);
    carto(&["new", p]);
    carto(&["page", "add", p, "--size", "A4"]);
    let added = carto(&[
        "color",
        "swatch",
        "add",
        p,
        "--cmyk",
        "100,72,0,6",
        "--name",
        "Navy",
    ]);
    let swatch = added[0].split_whitespace().nth(2).unwrap().to_string();
    carto(&[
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
    for name in ["press-a.icc", "press-b.icc", "junk.icc"] {
        let added = carto(&["asset", "add", p, path(&dir.path().join(name))]);
        assert_eq!(added, [name]);
    }
    let shown = carto(&["color", "profile", "show", p]);
    assert_eq!(shown[0], "rgb builtin:srgb ok “sRGB built-in”");
    assert!(shown[1].starts_with("cmyk none"), "{shown:?}");
    assert_eq!(shown[2], "intent relative_colorimetric");
    assert!(
        shown
            .iter()
            .any(|l| l.starts_with("asset asset:junk.icc invalid: ")),
        "{shown:?}"
    );

    let png = dir.path().join("p.png");
    let export = |out: &Path| {
        carto(&[
            "page",
            "export",
            p,
            "--page",
            "1",
            "--out",
            path(out),
            "--dpi",
            "72",
        ]);
        let mm = |v: f64| (v * 72.0 / 25.4).round() as u32;
        pixel(out, mm(45.0), mm(35.0))
    };
    assert_eq!(export(&png), [0, 67, 240], "the naive placeholder");

    // Assign: the values stay, the page is drawn through the profile.
    let navy = swatch_json(p);
    let assigned = carto(&["color", "profile", "assign", p, "--to", "press-a.icc"]);
    assert_eq!(
        assigned[0],
        "assigned asset:press-a.icc (relative_colorimetric): 2 value(s) keep their numbers, 0 skipped"
    );
    assert_eq!(swatch_json(p), navy);
    let shown = carto(&["color", "profile", "show", p]);
    assert_eq!(shown[1], "cmyk asset:press-a.icc ok “Generic CMYK Profile”");
    // transicc -t1 gives (−2.7, 74.3, 138.4) for this navy.
    let managed = export(&dir.path().join("assigned.png"));
    assert!(near(managed, [0, 74, 138]), "{managed:?}");

    // Preview: the report, and the package is untouched.
    let before = std::fs::read(package.join("project.json")).unwrap();
    let preview = carto(&[
        "color",
        "profile",
        "convert",
        p,
        "--to",
        "asset:press-b.icc",
        "--preview",
    ]);
    assert!(
        preview[0].starts_with("would convert to asset:press-b.icc"),
        "{preview:?}"
    );
    assert!(
        preview[1].contains("swatch “Navy” cmyk(100,72,0,6) → cmyk(96.03,69.73,4.1,7.89)"),
        "{preview:?}"
    );
    assert_eq!(std::fs::read(package.join("project.json")).unwrap(), before);

    // Convert: the swatch and its linked fill are rewritten.
    let converted = carto(&[
        "color",
        "profile",
        "convert",
        p,
        "--to",
        "press-b.icc",
        "--json",
    ]);
    let report: Value = serde_json::from_str(&converted[0]).unwrap();
    assert_eq!(report["applied"], true);
    assert_eq!(report["values"].as_array().unwrap().len(), 2);
    let value = swatch_json(p);
    assert_eq!(
        ["c", "m", "y", "k"].map(|k| value[k].as_f64().unwrap()),
        [96.03, 69.73, 4.1, 7.89]
    );
    let list = carto(&["art", "list", p]);
    assert!(
        list[0].contains("fill cmyk(96.03,69.73,4.1,7.89) swatch:"),
        "{list:?}"
    );

    // Refused at --to, saving nothing.
    let before = std::fs::read(package.join("project.json")).unwrap();
    for (args, why) in [
        (
            vec!["assign", p, "--to", "missing.icc"],
            "asset:missing.icc is not in the package's assets",
        ),
        (
            vec!["assign", p, "--to", "junk.icc"],
            "is not a valid ICC profile",
        ),
        (
            vec!["assign", p, "--to", "builtin:srgb"],
            "is a rgb profile, not cmyk",
        ),
        (vec!["convert", p, "--to", "none"], "needs a CMYK profile"),
    ] {
        let out = run(&[&["color", "profile"][..], &args].concat());
        assert!(!out.status.success(), "{args:?}");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(stderr.contains(why), "{args:?}: {stderr}");
    }
    assert_eq!(std::fs::read(package.join("project.json")).unwrap(), before);
}
