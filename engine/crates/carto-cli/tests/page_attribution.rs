//! #884 through the real binary: `carto page attribution add` over three
//! Overture layers lists one credit line, a Natural Earth layer makes the
//! block stale and `apply` adds its line, and `carto page export` writes the
//! credits as SVG `<text>` and as PDF text `pdftotext` prints (that half
//! skips without poppler). The layers are small squares whose source
//! records are built from the bundled catalog's own plans (D-3), written
//! into the package as an acquisition would; nothing makes a request.
use std::path::{Path, PathBuf};
use std::process::Command;

use carto_catalog::{
    Area, AreaKind, Catalog, Completeness, CredentialRef, GeographicBounds, PlanRequest,
    SourceSnapshot,
};
use carto_core::Bbox;
use serde_json::{Value, json};

const OVERTURE_OSM: &str = "© OpenStreetMap contributors, Overture Maps Foundation";
const NATURAL_EARTH: &str = "Made with Natural Earth";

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
    serde_json::from_str(&carto(args).join("\n")).unwrap()
}

fn path(p: &Path) -> &str {
    p.to_str().unwrap()
}

/// A source record for `dataset_id` as an acquisition stores it: the
/// bundled descriptor's release, licence and credit.
fn snapshot(dataset_id: &str) -> Value {
    let bounds = GeographicBounds {
        west: 9.0,
        south: 49.0,
        east: 11.0,
        north: 51.0,
    };
    let area = Area::freeze(
        AreaKind::MapExtent,
        bounds,
        "EPSG:4326",
        Bbox::new(9.0, 49.0, 11.0, 51.0),
        1,
    )
    .unwrap();
    let plan = Catalog::bundled()
        .plan(
            &PlanRequest {
                area_rule: Default::default(),
                dataset_id: dataset_id.into(),
                area: AreaKind::MapExtent,
                clip: true,
                layer_name: None,
                credential: CredentialRef::None,
                zoom: None,
                service_options: None,
                ogc_imagery: None,
            },
            area,
        )
        .unwrap();
    serde_json::to_value(SourceSnapshot {
        firms: None,
        class_legend: None,
        survey: None,
        overture: None,
        lookout: None,
        dataset_id: plan.dataset_id.clone(),
        provider_id: plan.provider_id.clone(),
        release: plan.release.clone(),
        plan_id: plan.plan_id.clone(),
        requested_area: plan.area.clone(),
        delivered_area: None,
        requested_detail: None,
        delivered_detail: None,
        delivered_count: None,
        completeness: Completeness::Complete,
        resolved_assets: Vec::new(),
        transformations: Vec::new(),
        feature_key: None,
        licence: plan.licence.clone(),
        attribution: plan.attribution.clone(),
        retrieved_on: "2026-10-30".into(),
        credential: CredentialRef::None,
        imagery: None,
        ogc_imagery: None,
    })
    .unwrap()
}

/// Add a one-square layer `name` to `package` and give it `dataset_id`'s
/// source record in the package's `project.json`.
fn catalog_layer(package: &Path, dir: &Path, name: &str, dataset_id: &str) {
    let file: PathBuf = dir.join(format!("{name}.geojson"));
    std::fs::write(
        &file,
        r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{"n":1},
        "geometry":{"type":"Polygon","coordinates":[[[9,49],[11,49],[11,51],[9,51],[9,49]]]}}]}"#,
    )
    .unwrap();
    carto(&["add", path(package), path(&file), "--name", name]);
    let project = package.join("project.json");
    let mut doc: Value = serde_json::from_slice(&std::fs::read(&project).unwrap()).unwrap();
    let layer = doc["layers"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|l| l["name"] == name)
        .unwrap();
    layer["provenance"] = json!({"kind": "catalog", "snapshot": snapshot(dataset_id)});
    std::fs::write(&project, serde_json::to_vec_pretty(&doc).unwrap()).unwrap();
    carto_testkit::unstamp_fixture(package);
}

fn has(tool: &str) -> bool {
    Command::new(tool).arg("-v").output().is_ok()
}

#[test]
fn an_attribution_block_from_the_cli_regenerates_and_exports_its_credits_as_text() {
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("a.bcarto");
    let p = path(&package);
    carto(&["new", p, "--crs", "EPSG:4326"]);
    for (name, dataset) in [
        ("Roads", "overture.transportation"),
        ("Buildings", "overture.buildings"),
        ("Paths", "overture.transportation"),
    ] {
        catalog_layer(&package, dir.path(), name, dataset);
    }
    carto(&["page", "add", p, "--size", "A4"]);
    let frame = json_of(&[
        "art",
        "add",
        p,
        "frame",
        "--page",
        "1",
        "--at",
        "20mm,20mm",
        "--size",
        "170mm,120mm",
        "--center",
        "10,50",
        "--scale",
        "5000000",
        "--json",
    ]);
    let frame_id = frame["node"]["id"].as_str().unwrap().to_owned();

    // Three Overture layers: one credit line.
    let added = json_of(&[
        "page",
        "attribution",
        "add",
        p,
        "--page",
        "1",
        "--at",
        "20mm,280mm",
        "--font",
        "Helvetica",
        "--size",
        "7pt",
        "--prefix",
        "Sources: ",
        "--json",
    ]);
    let id = added["node"]["id"].as_str().unwrap().to_owned();
    assert_eq!(added["node"]["kind"]["type"], "attribution");
    assert_eq!(added["node"]["kind"]["credits"], json!([OVERTURE_OSM]));
    let listed = carto(&["art", "list", p]);
    assert!(
        listed
            .iter()
            .any(|l| l.contains("attribution “Attribution 1”") && l.contains("credits 1")),
        "{listed:?}"
    );

    // A Natural Earth layer: stale until applied, then one more line.
    catalog_layer(
        &package,
        dir.path(),
        "Countries",
        "natural-earth.ne_110m_admin_0_countries",
    );
    let got = json_of(&["page", "attribution", "get", p, &id, "--json"]);
    assert_eq!(got["stale"], true);
    assert_eq!(got["current"], json!([OVERTURE_OSM, NATURAL_EARTH]));
    let lines = carto(&["page", "attribution", "get", p, &id]);
    assert!(lines.iter().any(|l| l.starts_with("stale")), "{lines:?}");
    let applied = carto(&["page", "attribution", "apply", p, &id]);
    assert_eq!(
        applied,
        [
            "regenerated 2 credit(s), was 1".to_string(),
            format!("credit “{OVERTURE_OSM}”"),
            format!("credit “{NATURAL_EARTH}”"),
        ]
    );
    assert_eq!(
        carto(&["page", "attribution", "apply", p, &id]),
        ["credits are current (2)"]
    );

    // Scoped to the frame and given a separator: still both credits, on
    // one line.
    let edited = carto(&[
        "page",
        "attribution",
        "set",
        p,
        &id,
        "--frame",
        &frame_id,
        "--separator",
        " · ",
    ]);
    assert!(edited[0].starts_with("attribution edited"), "{edited:?}");
    let got = json_of(&["page", "attribution", "get", p, &id, "--json"]);
    assert_eq!(got["stale"], false);
    assert_eq!(
        got["layout"]["lines"][0]["text"],
        format!("Sources: {OVERTURE_OSM} · {NATURAL_EARTH}")
    );
    // Credits are regenerated, never typed in.
    let refused = run(&["page", "attribution", "set", p, &id]);
    assert!(!refused.status.success());

    // The credits are real text in the SVG and the PDF.
    let svg = dir.path().join("a.svg");
    carto(&["page", "export", p, "--page", "1", "--out", path(&svg)]);
    let text = std::fs::read_to_string(&svg).unwrap();
    assert!(text.contains("<text "), "{text}");
    assert!(text.contains(NATURAL_EARTH), "{text}");
    assert!(text.contains("Overture Maps Foundation"), "{text}");
    let pdf = dir.path().join("a.pdf");
    carto(&["page", "export", p, "--page", "1", "--out", path(&pdf)]);
    if !has("pdftotext") {
        eprintln!(
            "skipped the pdftotext half of \
             an_attribution_block_from_the_cli_regenerates_and_exports_its_credits_as_text: \
             no poppler"
        );
        return;
    }
    let out = Command::new("pdftotext")
        .arg(&pdf)
        .arg("-")
        .output()
        .unwrap();
    assert!(out.status.success());
    let printed = String::from_utf8(out.stdout).unwrap();
    assert!(
        printed.contains(&format!("Sources: {OVERTURE_OSM} · {NATURAL_EARTH}")),
        "{printed}"
    );
}
