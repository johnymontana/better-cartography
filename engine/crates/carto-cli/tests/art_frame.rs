//! #844's acceptance through the real binary on the Natural Earth fixture:
//! `carto art add frame`, then `carto page export` at 150 and 300 dpi gives
//! the same physical page (pHYs) with the map drawn in the frame, and
//! `carto capability invoke … view.extent.get` is the same before and
//! after. A frame turns (#895) by `art set --rotation` and `art rotate`,
//! and `art get` prints the angle as given. Skips, saying `make fixtures`,
//! when the fixture is absent.
use std::path::{Path, PathBuf};
use std::process::Command;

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

fn countries() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../testdata/natural-earth/ne_110m_admin_0_countries.geojson")
}

/// (width, height, pixels per metre, RGB) of a PNG.
fn decode(file: &Path) -> (u32, u32, u32, Vec<u8>) {
    let decoder = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(file).unwrap()));
    let mut reader = decoder.read_info().unwrap();
    let dims = reader.info().pixel_dims.expect("pHYs");
    let mut buf = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut buf).unwrap();
    assert_eq!(info.color_type, png::ColorType::Rgb);
    buf.truncate(info.buffer_size());
    (info.width, info.height, dims.xppu, buf)
}

#[test]
fn a_frame_exports_at_150_and_300_dpi_and_the_map_view_is_unchanged() {
    if !countries().exists() {
        eprintln!(
            "skipped a_frame_exports_at_150_and_300_dpi_and_the_map_view_is_unchanged: run `make fixtures`"
        );
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("f.bcarto");
    let p = path(&package);
    carto(&["new", p, "--crs", "EPSG:32632"]);
    carto(&["add", p, path(&countries())]);
    carto(&["page", "add", p, "--size", "A4"]);
    let extent_get = || carto(&["capability", "invoke", p, "view.extent.get"]);
    let result = |lines: Vec<String>| -> serde_json::Value {
        serde_json::from_str::<serde_json::Value>(&lines[0]).unwrap()["result"].clone()
    };
    let before_add = result(extent_get());
    let added = carto(&[
        "art",
        "add",
        p,
        "frame",
        "--page",
        "1",
        "--at",
        "20mm,20mm",
        "--size",
        "101.6mm,76.2mm",
        "--center",
        "652049.037,5207105.327",
        "--scale",
        "25000",
        "--fill",
        "#ffffff",
        "--stroke",
        "#000000",
    ]);
    assert!(added[0].starts_with("added 1.1 "), "{added:?}");
    assert!(
        added[0].contains(
            " frame “Map 1” at 20,20 mm size 101.6×76.2 mm centre 652049.037,5207105.327 \
             scale 1:25000 fill #ffffff stroke #000000 0.35 mm"
        ),
        "{added:?}"
    );
    let id = added[0].split(' ').nth(2).unwrap().to_string();
    let got = carto(&["art", "get", p, &id]);
    assert_eq!(
        got[1],
        "map EPSG:32632 extent 650779.037,5206152.827–653319.037,5208057.827"
    );
    // Adding the frame is an edit (the revision moves), not a view change.
    let before = extent_get();
    assert_eq!(
        result(before.clone()),
        before_add,
        "the frame moved the view"
    );
    let mut pixels = Vec::new();
    for dpi in [150u32, 300] {
        let out = dir.path().join(format!("p{dpi}.png"));
        let lines = carto(&[
            "page",
            "export",
            p,
            "--page",
            "1",
            "--out",
            path(&out),
            "--dpi",
            &dpi.to_string(),
        ]);
        let (w, h, ppm, rgb) = decode(&out);
        let side = |mm: f64| (mm / 25.4 * f64::from(dpi)).round() as u32;
        assert_eq!((w, h), (side(210.0), side(297.0)));
        assert_eq!(ppm, (f64::from(dpi) / 0.0254).round() as u32);
        assert_eq!(
            lines,
            [format!(
                "wrote {} ({w}×{h} px at {dpi} dpi, 210×297 mm)",
                out.display()
            )]
        );
        // The frame's centre (70.8 mm, 58.1 mm) is inside Austria or
        // Italy: country fill, not the frame's white or the page's.
        let at = |x_mm: f64, y_mm: f64| {
            let (x, y) = (
                (x_mm / 25.4 * f64::from(dpi)) as usize,
                (y_mm / 25.4 * f64::from(dpi)) as usize,
            );
            let i = (y * w as usize + x) * 3;
            [rgb[i], rgb[i + 1], rgb[i + 2]]
        };
        pixels.push((at(70.8, 58.1), at(15.0, 58.1)));
    }
    for (inside, outside) in &pixels {
        assert_ne!(*inside, [0xff; 3], "the map is drawn in the frame");
        assert_eq!(*outside, [0xff; 3], "nothing is drawn outside it");
    }
    assert_eq!(pixels[0], pixels[1], "the same colours at both resolutions");
    assert_eq!(extent_get(), before, "view.extent.get, byte for byte");

    // #895: the map turns in the box, kept as given, and `art get` says
    // so; `--rotation 0` turns it back exactly; `art rotate` turns the box
    // on the page.
    let list = carto(&["art", "list", p, "--json"]);
    let turned = carto(&["art", "set", p, &id, "--rotation", "390"]);
    assert!(turned[0].starts_with("view changed "), "{turned:?}");
    assert!(turned[0].contains(" turned 390°"), "{turned:?}");
    let got = carto(&["art", "get", p, &id]);
    assert_eq!(got[2], "scale fixed 1:25000 turned 390°", "{got:?}");
    let json: serde_json::Value =
        serde_json::from_str(&carto(&["art", "get", p, &id, "--json"])[0]).unwrap();
    assert_eq!(json["rotation_deg"], 390.0);
    carto(&["art", "set", p, &id, "--rotation", "0"]);
    assert_eq!(carto(&["art", "list", p, "--json"]), list);
    let rotated = carto(&["art", "rotate", p, &id, "30"]);
    assert!(!rotated.is_empty(), "{rotated:?}");
    let node: serde_json::Value =
        serde_json::from_str(&carto(&["art", "get", p, &id, "--json"])[0]).unwrap();
    let t = node["node"]["transform"].as_array().unwrap();
    let (a, b) = (t[0].as_f64().unwrap(), t[1].as_f64().unwrap());
    assert!((b.atan2(a).to_degrees() - 30.0).abs() < 1e-9, "{t:?}");
    // The CLI's view edits change it, and --clip false is kept.
    let set = carto(&["art", "set", p, &id, "--scale", "50000", "--clip", "false"]);
    assert!(set[0].starts_with("view changed "), "{set:?}");
    assert!(set[0].contains("scale 1:50000 unclipped"), "{set:?}");
    assert_eq!(result(extent_get()), before_add);
}

/// #850's CLI path on the Natural Earth fixture: an A2 page with a main
/// frame given EPSG:32632 and a fit extent and a locator given EPSG:3857;
/// `art get` prints the policy and resolved scale, `art list` shows `fit`;
/// an unknown CRS is refused with the package unchanged; `--scale` goes
/// back to a fixed scale and `--project-crs` to the project CRS. Both pages
/// export at 150 and 300 dpi. Skips, saying `make fixtures`, without it.
#[test]
fn art_set_gives_a_frame_its_own_crs_and_fit_extent() {
    if !countries().exists() {
        eprintln!("skipped art_set_gives_a_frame_its_own_crs_and_fit_extent: run `make fixtures`");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("crs.bcarto");
    let p = path(&package);
    carto(&["new", p, "--crs", "EPSG:8857"]);
    carto(&["add", p, path(&countries())]);
    carto(&["page", "add", p, "--size", "A2"]);
    let add = |at: &str, size: &str, center: &str, scale: &str| {
        let added = carto(&[
            "art", "add", p, "frame", "--page", "1", "--at", at, "--size", size, "--center",
            center, "--scale", scale, "--fill", "#ffffff", "--stroke", "#000000",
        ]);
        added[0].split(' ').nth(2).unwrap().to_string()
    };
    let main = add("30mm,30mm", "360mm,400mm", "0,0", "1000000");
    let locator = add("30mm,460mm", "120mm,90mm", "0,0", "50000000");
    let set = carto(&[
        "art",
        "set",
        p,
        &main,
        "--crs",
        "EPSG:32632",
        "--fit-extent",
        "300000,4900000,900000,5500000",
    ]);
    assert!(set[0].starts_with("view changed "), "{set:?}");
    assert!(
        set[0].contains("fit 300000,4900000–900000,5500000 crs EPSG:32632"),
        "{set:?}"
    );
    let set = carto(&[
        "art",
        "set",
        p,
        &locator,
        "--crs",
        "EPSG:3857",
        "--center",
        "1113194.908,6446275.841",
    ]);
    assert!(set[0].contains("crs EPSG:3857"), "{set:?}");
    let got = carto(&["art", "get", p, &main]);
    assert!(
        got[1].starts_with("map EPSG:32632 extent 300000,"),
        "{got:?}"
    );
    assert!(got[2].starts_with("scale fit 1:"), "{got:?}");
    assert!(got[2].ends_with(" centre 600000,5200000"), "{got:?}");
    let json: serde_json::Value =
        serde_json::from_str(&carto(&["art", "get", p, &main, "--json"])[0]).unwrap();
    assert_eq!(json["scale_policy"], "fit_extent");
    assert_eq!(json["crs"], "EPSG:32632");
    let got = carto(&["art", "get", p, &locator]);
    assert!(got[1].starts_with("map EPSG:3857 extent "), "{got:?}");
    assert_eq!(got[2], "scale fixed 1:50000000");

    // An unknown CRS fails and changes nothing in the package.
    let saved = std::fs::read(package.join("project.json")).unwrap();
    let refused = run(&["art", "set", p, &main, "--crs", "EPSG:999999"]);
    assert!(!refused.status.success());
    let err = String::from_utf8_lossy(&refused.stderr);
    assert!(err.contains("EPSG:999999"), "{err}");
    assert_eq!(std::fs::read(package.join("project.json")).unwrap(), saved);

    for dpi in [150u32, 300] {
        let out = dir.path().join(format!("a2-{dpi}.png"));
        carto(&[
            "page",
            "export",
            p,
            "--page",
            "1",
            "--out",
            path(&out),
            "--dpi",
            &dpi.to_string(),
        ]);
        let (w, h, _, rgb) = decode(&out);
        let side = |mm: f64| (mm / 25.4 * f64::from(dpi)).round() as u32;
        assert_eq!((w, h), (side(420.0), side(594.0)));
        // Mid-frame lies in the Alps for the main frame (country fill).
        let x = (210.0 / 25.4 * f64::from(dpi)) as usize;
        let y = (230.0 / 25.4 * f64::from(dpi)) as usize;
        let i = (y * w as usize + x) * 3;
        assert_ne!(
            &rgb[i..i + 3],
            &[0xff; 3],
            "{dpi} dpi: the main map is drawn"
        );
    }

    // Back to a fixed scale and the project CRS.
    let set = carto(&[
        "art",
        "set",
        p,
        &main,
        "--scale",
        "2000000",
        "--project-crs",
    ]);
    assert!(set[0].contains("scale 1:2000000"), "{set:?}");
    assert!(!set[0].contains("crs "), "{set:?}");
    let got = carto(&["art", "get", p, &main]);
    assert!(got[1].starts_with("map EPSG:8857 "), "{got:?}");
    assert_eq!(got[2], "scale fixed 1:2000000");
}

/// #847: `carto art add frame` without --at, --size, --center or --scale
/// fills the page's margin box and shows the map view's centre at a round
/// scale fitting the view; `view.extent.get` is unchanged. Needs no
/// fixture: a project without layers keeps its default view.
#[test]
fn a_frame_is_added_without_a_box_or_view_from_the_cli() {
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("d.bcarto");
    let p = path(&package);
    carto(&["new", p, "--crs", "EPSG:3857"]);
    carto(&["page", "add", p, "--size", "A4"]);
    // The result, byte for byte; the revision moves, as the add is an edit.
    let extent_get = || {
        let lines = carto(&["capability", "invoke", p, "view.extent.get"]);
        serde_json::from_str::<serde_json::Value>(&lines[0]).unwrap()["result"].to_string()
    };
    let before = extent_get();
    let added = carto(&["art", "add", p, "frame", "--page", "1", "--json"]);
    let record: serde_json::Value = serde_json::from_str(&added[0]).unwrap();
    let view = &record["node"]["kind"]["view"];
    // The default view is the whole Web Mercator square, 40 075 km a
    // side, on a 595.28 pt wide A4 box: 1 : 190.8 M nominal, so 1 : 200 M.
    assert_eq!(view["center"], serde_json::json!([0.0, 0.0]));
    assert_eq!(view["scale_denominator"], 200_000_000.0);
    assert_eq!(record["bounds_pt"][0], 0.0);
    assert_eq!(extent_get(), before, "view.extent.get, byte for byte");
}
