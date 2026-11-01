//! #874's acceptance through the real binary: `carto art add image` places
//! a synthetic JPEG (owner decision D-3: generated, never committed), `art
//! crop` cuts it to 945 pixels across 80 mm, `art get --json` reports the
//! asset's sha256, the crop and 300 ppi, and `page export --dpi 300`
//! draws the kept half where it was on the page.
use std::path::Path;
use std::process::Command;

use carto_data::placed_image::test_images::encode;

fn carto(args: &[&str]) -> Vec<String> {
    let output = Command::new(env!("CARGO_BIN_EXE_carto"))
        .env("CARTO_JOB_JOURNAL_DIR", "")
        .args(args)
        .output()
        .unwrap();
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

#[test]
fn an_image_is_placed_cropped_and_read_from_the_cli() {
    let dir = tempfile::tempdir().unwrap();
    // 1890 × 1260: red on the left half, green on the right.
    let jpeg = encode("JPEG", 1890, 1260, 3, &["QUALITY=95"], &[], |x, _| {
        if x < 945 {
            vec![220, 30, 30]
        } else {
            vec![30, 200, 60]
        }
    });
    let photo = dir.path().join("photo.jpg");
    std::fs::write(&photo, &jpeg).unwrap();
    let package = dir.path().join("map.bcarto");
    let p = path(&package);
    carto(&["new", p, "--name", "Demo"]);
    carto(&["page", "add", p, "--size", "A4"]);
    let added = carto(&[
        "art",
        "add",
        p,
        "image",
        "--page",
        "1",
        "--file",
        path(&photo),
        "--at",
        "20mm,20mm",
        "--width",
        "160mm",
        "--json",
    ]);
    let record: serde_json::Value = serde_json::from_str(&added[0]).unwrap();
    let id = record["node"]["id"].as_str().unwrap().to_string();
    let cropped = carto(&["art", "crop", p, &id, "--px", "945,0,945,1260"]);
    assert!(
        cropped[0].starts_with("cropped ") && cropped[0].contains("at 100,20 mm size 80×106.67 mm"),
        "{cropped:?}"
    );
    let got = carto(&["art", "get", p, &id, "--json"]);
    let image: serde_json::Value = serde_json::from_str(&got[0]).unwrap();
    let sha = image["image"]["sha256"].as_str().unwrap();
    assert_eq!(sha.len(), 64);
    assert_eq!(
        image["image"]["crop_px"],
        serde_json::json!([945.0, 0.0, 945.0, 1260.0])
    );
    let ppi = image["image"]["effective_ppi"][0].as_f64().unwrap();
    assert!((ppi - 300.0).abs() < 0.1, "{ppi}");
    assert!(package.join("assets/photo.jpg").is_file());
    let text = carto(&["art", "get", p, &id]);
    assert!(
        text[1].starts_with(&format!("ppi 300×300 sha256 {sha}")),
        "{text:?}"
    );
    // Placing the same bytes again, on a second page, reuses the asset.
    carto(&["page", "add", p, "--size", "A4"]);
    carto(&[
        "art",
        "add",
        p,
        "image",
        "--page",
        "2",
        "--file",
        path(&photo),
    ]);
    let assets = std::fs::read_dir(package.join("assets")).unwrap().count();
    assert_eq!(assets, 1);
    // Page 1 at 300 dpi: the kept green half at 100–180 mm across, and
    // nothing where the red half was cut away.
    let out = dir.path().join("page.png");
    carto(&[
        "page",
        "export",
        p,
        "--page",
        "1",
        "--dpi",
        "300",
        "--out",
        path(&out),
    ]);
    let decoder = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(&out).unwrap()));
    let mut reader = decoder.read_info().unwrap();
    let mut buf = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut buf).unwrap();
    assert_eq!((info.width, info.height), (2480, 3508));
    let channels = info.color_type.samples();
    let at_mm = |x: f64, y: f64| {
        let (px, py) = ((x / 25.4 * 300.0) as usize, (y / 25.4 * 300.0) as usize);
        let i = (py * info.width as usize + px) * channels;
        [buf[i], buf[i + 1], buf[i + 2]]
    };
    let green = at_mm(140.0, 60.0);
    assert!(green[1] > 150 && green[0] < 80, "{green:?}");
    assert_eq!(
        at_mm(60.0, 60.0),
        [255, 255, 255],
        "the red half is cut away"
    );
}
