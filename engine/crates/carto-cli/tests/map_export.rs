//! Real CLI process versus immutable Session output from exactly one package.
mod fixture {
    include!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../testdata/terrain/export/adapter_fixture.rs"
    ));
}
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    process::Command,
};
fn files(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    fn walk(root: &Path, p: &Path, out: &mut BTreeMap<PathBuf, Vec<u8>>) {
        for entry in std::fs::read_dir(p).unwrap() {
            let p = entry.unwrap().path();
            if p.is_dir() {
                walk(root, &p, out)
            } else {
                out.insert(
                    p.strip_prefix(root).unwrap().to_owned(),
                    std::fs::read(p).unwrap(),
                );
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(root, root, &mut out);
    out
}
#[test]
fn actual_cli_render_refuses_partial_terrain_png_and_preserves_existing_output() {
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("map.bcarto");
    fixture::create(&package, &dir.path().join("dem.tif"));
    let before = files(&package);
    for gpu in [false, true] {
        let out = dir.path().join(if gpu { "gpu.png" } else { "cpu.png" });
        std::fs::write(&out, b"existing destination").unwrap();
        let mut command = Command::new(env!("CARGO_BIN_EXE_carto"));
        command
            .env("CARTO_JOB_JOURNAL_DIR", "")
            .arg("render")
            .arg(&package)
            .arg("--out")
            .arg(&out)
            .args(["--width", "65", "--height", "67"]);
        if gpu {
            command.arg("--gpu");
        }
        let result = command.output().unwrap();
        assert!(!result.status.success());
        let error = String::from_utf8_lossy(&result.stderr);
        assert!(error.contains("prepared Final scene"), "{error}");
        assert!(error.contains("carto export"), "{error}");
        assert_eq!(std::fs::read(out).unwrap(), b"existing destination");
        assert_eq!(files(&package), before);
    }
    let help = Command::new(env!("CARGO_BIN_EXE_carto"))
        .args(["render", "--help"])
        .output()
        .unwrap();
    assert!(help.status.success());
    assert!(String::from_utf8_lossy(&help.stdout).contains("carto export"));
}

#[test]
fn actual_cli_relief_export_matches_session_pixels_georeferencing_and_preserves_package() {
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("map.bcarto");
    let (session, _) = fixture::create(&package, &dir.path().join("dem.tif"));
    let before = files(&package);
    let project = session.project_json().unwrap();
    let undo = session.undo_label().map(str::to_owned);
    let expected = dir.path().join("session.png");
    fixture::shared_png(&session, &expected);
    let actual = dir.path().join("cli.png");
    let output = Command::new(env!("CARGO_BIN_EXE_carto"))
        .env("CARTO_JOB_JOURNAL_DIR", "")
        .arg("export")
        .arg(&package)
        .arg("--out")
        .arg(&actual)
        .args([
            "--width",
            "65",
            "--height",
            "67",
            "--dpi",
            "150",
            "--transparent",
            "--world-file",
            "--progress",
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let a = carto_testkit::golden::read_png(&actual).unwrap();
    let e = carto_testkit::golden::read_png(&expected).unwrap();
    assert_eq!((a.width, a.height), (65, 67));
    assert_eq!(a.rgba, e.rgba);
    assert!(
        a.rgba.chunks_exact(4).any(|p| p[3] > 0 && p[0] != p[2]),
        "nonblank colored relief"
    );
    assert!(
        a.rgba.chunks_exact(4).any(|p| p[3] == 0),
        "missing coverage retained"
    );
    for extension in ["pgw", "prj"] {
        assert_eq!(
            std::fs::read(actual.with_extension(extension)).unwrap(),
            std::fs::read(expected.with_extension(extension)).unwrap()
        );
    }
    assert_eq!(files(&package), before);
    assert_eq!(session.project_json().unwrap(), project);
    assert_eq!(session.undo_label(), undo.as_deref());
}

fn export_command(package: &Path, output: &Path, args: &[&str]) {
    let result = Command::new(env!("CARGO_BIN_EXE_carto"))
        .env("CARTO_JOB_JOURNAL_DIR", "")
        .arg("export")
        .arg(package)
        .arg("--out")
        .arg(output)
        .args(args)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
}

#[test]
fn terrain_free_m1_svg_assets_and_css_pixel_size_retain_the_legacy_contract() {
    let dir = tempfile::tempdir().unwrap();
    let vector = dir.path().join("points.geojson");
    std::fs::write(
        &vector,
        r#"{"type":"FeatureCollection","features":[
        {"type":"Feature","properties":{},"geometry":{"type":"Point","coordinates":[0,0]}},
        {"type":"Feature","properties":{},"geometry":{"type":"Point","coordinates":[0.5,0.5]}},
        {"type":"Feature","properties":{},"geometry":{"type":"Point","coordinates":[1,1]}}]}"#,
    )
    .unwrap();
    let asset = dir.path().join("reuse.svg");
    std::fs::write(&asset, r##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><defs><path id="shape" d="M0 0L10 0L10 10L0 10Z"/></defs><use href="#shape" fill="#e53935"/></svg>"##).unwrap();
    let mut session = carto_session::Session::new("M1 vector-only export");
    let layer = session.import_vector(&vector, None).unwrap();
    session.import_asset(&asset).unwrap();
    session.set_style_json(&layer.id, r##"{"rules":[{"name":"M1 SVG marker","symbol":{"layers":[{"type":"svg_marker","asset":"reuse.svg","size":14,"fill":"#e53935"}]}}]}"##).unwrap();
    assert!(!session.has_terrain_layers());
    let package = dir.path().join("m1.bcarto");
    session.save_package(&package).unwrap();
    let before = files(&package);
    let svg = dir.path().join("m1.svg");
    export_command(
        &package,
        &svg,
        &["--width", "80", "--height", "40", "--unit", "px"],
    );
    let text = std::fs::read_to_string(&svg).unwrap();
    assert!(text.contains("width=\"80px\" height=\"40px\""), "{text}");
    assert!(text.contains("viewBox=\"0 0 80 40\""));
    assert!(
        text.contains("fill=\"#e53935\""),
        "resolved SVG use remains a real marker"
    );
    let options = carto_session::RasterExportOptions {
        size: carto_session::ExportSize::Pixels {
            width: 80,
            height: 40,
            dpi: 72.,
        },
        ..carto_session::RasterExportOptions::default()
    };
    let expected = dir.path().join("expected.png");
    session
        .prepare_raster_export(&options)
        .unwrap()
        .run(&expected, &mut |_| true)
        .unwrap();
    let actual = dir.path().join("m1.png");
    export_command(&package, &actual, &["--width", "80", "--height", "40"]);
    assert_eq!(
        carto_testkit::golden::read_png(&actual).unwrap().rgba,
        carto_testkit::golden::read_png(&expected).unwrap().rgba
    );
    assert_eq!(files(&package), before);
}

#[test]
fn terrain_svg_css_size_is_fixed_while_embedded_dpi_changes_sampling() {
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("terrain.bcarto");
    let (session, _) = fixture::create(&package, &dir.path().join("dem.tif"));
    assert!(session.has_terrain_layers());
    for dpi in ["72", "144"] {
        let out = dir.path().join(format!("terrain-{dpi}.svg"));
        export_command(
            &package,
            &out,
            &[
                "--width", "96", "--height", "48", "--unit", "px", "--dpi", dpi,
            ],
        );
        let text = std::fs::read_to_string(out).unwrap();
        assert!(text.contains("width=\"96px\" height=\"48px\""), "{text}");
        assert!(text.contains("viewBox=\"0 0 72 36\""));
        assert!(text.contains("data:image/png;base64,"));
    }
}
