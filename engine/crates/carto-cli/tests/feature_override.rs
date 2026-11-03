//! #876's acceptance through the real binary on synthetic squares (owner
//! decision D-3): `feature override set --fill '#c00'` turns one square red
//! in the export, `carto sql` shows its geometry unchanged, `get` reports
//! each field's origin, `remove` gives the rule colour back, the edit
//! survives a fresh process (save and reopen), and a frame-local override
//! reaches the page export's frame but not the map export.
use std::path::Path;
use std::process::Command;

use serde_json::Value;

const SQUARES: &str = r#"{"type":"FeatureCollection","features":[
  {"type":"Feature","properties":{"code":"A"},"geometry":{"type":"Polygon","coordinates":[[[0,0],[4,0],[4,4],[0,4],[0,0]]]}},
  {"type":"Feature","properties":{"code":"B"},"geometry":{"type":"Polygon","coordinates":[[[6,0],[10,0],[10,4],[6,4],[6,0]]]}}
]}"#;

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

const RED: [u8; 3] = [0xcc, 0, 0];

#[test]
fn an_override_recolours_the_export_and_leaves_the_geometry() {
    if let Err(e) = carto_data::Database::open_in_memory() {
        eprintln!("skipped: spatial extension unavailable ({e})");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let squares = dir.path().join("sq.geojson");
    std::fs::write(&squares, SQUARES).unwrap();
    let package = dir.path().join("a.bcarto");
    let p = path(&package);
    carto(&["new", p, "--crs", "EPSG:4326"]);
    carto(&["add", p, path(&squares)]);
    let layer = carto(&["layers", p])[0]
        .split_whitespace()
        .last()
        .unwrap()
        .to_string();
    let db = package.join("data.duckdb");
    let sql = "SELECT rowid, md5(CAST(ST_AsWKB(geom) AS VARCHAR)) AS g FROM sq WHERE code = 'B'";
    let before_sql = carto(&["sql", "--db", path(&db), sql]);
    let row: Value = serde_json::from_str(&before_sql[0]).unwrap();
    let key = row["rowid"].to_string();

    // B's centre (8° E, 2° N) in a 200 × 100 export of −1…11° E, −3…7° N
    // (widened to the page's aspect, the export's map scale applied).
    let export = |name: &str| {
        let out = dir.path().join(name);
        carto(&[
            "export",
            p,
            "-o",
            path(&out),
            "--width",
            "200",
            "--height",
            "100",
            "--extent=-1,-3,11,7",
        ]);
        pixel(&out, 130, 50)
    };
    let rule = export("before.png");
    assert_ne!(rule, RED);

    let set = run(&[
        "feature", "override", "set", p, &layer, "--key", &key, "--fill", "#c00",
    ]);
    assert!(
        set.status.success(),
        "{}",
        String::from_utf8_lossy(&set.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&set.stdout).trim(),
        format!("overrode {key} in layer: fill=#cc0000")
    );
    assert!(String::from_utf8_lossy(&set.stderr).contains("keyed by rowid"));
    assert_eq!(export("after.png"), RED, "the export shows B red");
    assert_eq!(
        carto(&["sql", "--db", path(&db), sql]),
        before_sql,
        "carto sql shows the geometry unchanged"
    );
    let get = carto(&["feature", "override", "get", p, &layer, "--key", &key]);
    assert_eq!(get[0], "fill #cc0000 (layer)");
    assert!(get[1].ends_with("(rule)"), "{get:?}");
    let json: Value = serde_json::from_str(
        &carto(&[
            "feature", "override", "get", p, &layer, "--key", &key, "--json",
        ])
        .join("\n"),
    )
    .unwrap();
    assert_eq!(json["fields"]["fill"]["origin"], "layer");
    assert_eq!(json["rowid"].to_string(), key);

    // Unknown keys are refused and change nothing.
    let bad = run(&[
        "feature", "override", "set", p, &layer, "--key", "7", "--fill", "#00f",
    ]);
    assert!(!bad.status.success());
    assert!(String::from_utf8_lossy(&bad.stderr).contains("no feature has rowid 7"));

    // Remove: the rule colour is back.
    let removed = carto(&["feature", "override", "remove", p, &layer, "--key", &key]);
    assert_eq!(
        removed,
        [format!("removed the override of {key} in layer: none")]
    );
    assert_eq!(export("removed.png"), rule);
    assert!(carto(&["feature", "override", "list", p, &layer]).is_empty());
}

/// A frame-local override shows in its frame on the page export, not in
/// the map export.
#[test]
fn a_frame_override_shows_in_the_page_export_only() {
    if let Err(e) = carto_data::Database::open_in_memory() {
        eprintln!("skipped: spatial extension unavailable ({e})");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let squares = dir.path().join("sq.geojson");
    std::fs::write(&squares, SQUARES).unwrap();
    let package = dir.path().join("a.bcarto");
    let p = path(&package);
    carto(&["new", p, "--crs", "EPSG:4326"]);
    carto(&["add", p, path(&squares)]);
    let layer = carto(&["layers", p])[0]
        .split_whitespace()
        .last()
        .unwrap()
        .to_string();
    let page: Value =
        serde_json::from_str(&carto(&["page", "add", p, "--size", "A4", "--json"]).join("\n"))
            .unwrap();
    let page = page["id"].as_str().unwrap().to_string();
    let frame: Value = serde_json::from_str(
        &carto(&[
            "art", "add", p, "frame", "--page", &page, "--at", "0,0", "--size", "200,100",
            "--center", "5,2", "--scale", "20000000", "--json",
        ])
        .join("\n"),
    )
    .unwrap();
    let frame = frame["node"]["id"].as_str().unwrap().to_string();
    carto(&[
        "feature", "override", "set", p, &layer, "--key", "1", "--frame", &frame, "--fill", "#c00",
    ]);
    let listed = carto(&["feature", "override", "list", p, &layer]);
    assert_eq!(listed, [format!("frame:{frame} 1 fill=#cc0000")]);
    let page_png = dir.path().join("page.png");
    carto(&[
        "page",
        "export",
        p,
        "--page",
        &page,
        "-o",
        path(&page_png),
        "--dpi",
        "72",
    ]);
    // B's centre is 3° east of the frame's centre: 3° at 1:20 000 000 is
    // about 334 km / 20 000 000 = 16.7 mm, about 47 pt right of 100 pt.
    let found = (130..165).any(|x| pixel(&page_png, x, 50) == RED);
    assert!(found, "the frame draws B red");
    let map = dir.path().join("map.png");
    carto(&[
        "export",
        p,
        "-o",
        path(&map),
        "--width",
        "200",
        "--height",
        "100",
        "--extent=-1,-3,11,7",
    ]);
    assert_ne!(pixel(&map, 130, 50), RED, "the map export does not");
}

#[test]
fn cli_moves_road_representation_without_writing_the_source_geometry() {
    if let Err(e) = carto_data::Database::open_in_memory() {
        eprintln!("skipped: spatial unavailable ({e})");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("roads.geojson");
    std::fs::write(&source,r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{"name":"Access road"},"geometry":{"type":"LineString","coordinates":[[1,1],[8,1],[15,1]]}}]}"#).unwrap();
    let pkg = dir.path().join("roads.bcarto");
    let p = path(&pkg);
    carto(&["new", p, "--crs", "EPSG:4326"]);
    carto(&["add", p, path(&source)]);
    let layer = carto(&["layers", p])[0]
        .split_whitespace()
        .last()
        .unwrap()
        .to_owned();
    carto(&[
        "feature", "override", "set", p, &layer, "--key", "0", "--stroke", "#cc0000",
    ]);
    let red_at_crest = |file: &str| {
        let out = dir.path().join(file);
        carto(&[
            "export",
            p,
            "-o",
            path(&out),
            "--width",
            "160",
            "--height",
            "80",
            "--extent=0,-1,16,7",
        ]);
        // The new road crest is (8,5). Check the antialiased stroke at its
        // nominal pixel position instead of accepting a changed file hash.
        (77..84).any(|x| {
            (18..24).any(|y| {
                let [r, g, b] = pixel(&out, x, y);
                r.saturating_sub(g) > 24 && r.saturating_sub(b) > 24
            })
        })
    };
    assert!(!red_at_crest("original.png"));
    let db = pkg.join("data.duckdb");
    let sql = [
        "sql",
        "--db",
        path(&db),
        "SELECT rowid, name, ST_AsText(geom) AS wkt, sha256(ST_AsWKB(geom)) AS digest FROM roads",
    ];
    let original = carto(&sql);
    let inspect = || -> Value {
        serde_json::from_str(
            &carto(&[
                "feature", "override", "geometry", "get", p, &layer, "--key", "0",
            ])
            .join("\n"),
        )
        .unwrap()
    };
    let before = inspect();
    let geometry = r#"{"type":"LineString","coordinates":[[1,1],[8,5],[15,1]]}"#;
    let set = [
        "feature",
        "override",
        "geometry",
        "set",
        p,
        &layer,
        "--key",
        "0",
        "--document-id",
        before["document_id"].as_str().unwrap(),
        "--base-hash",
        before["base_hash"].as_str().unwrap(),
        "--revision",
        &before["revision"].to_string(),
        "--path",
        geometry,
    ];
    carto(&set);
    assert!(
        !run(&set).status.success(),
        "the stale write did not replace newer art"
    );
    assert!(
        red_at_crest("edited.png"),
        "the exported road reaches its displaced crest"
    );
    let after = inspect();
    assert_eq!(after["source_path"], before["source_path"]);
    assert_eq!(
        serde_json::from_value::<carto_core::feature_override::SourcePath>(
            after["representation"]["path"].clone()
        )
        .unwrap(),
        serde_json::from_str::<carto_core::feature_override::SourcePath>(geometry).unwrap()
    );
    assert_eq!(carto(&sql), original);
    carto(&[
        "feature",
        "override",
        "geometry",
        "reset",
        p,
        &layer,
        "--key",
        "0",
        "--document-id",
        before["document_id"].as_str().unwrap(),
        "--base-hash",
        before["base_hash"].as_str().unwrap(),
        "--revision",
        &after["revision"].to_string(),
    ]);
    assert_eq!(inspect()["origin"], "source");
}

#[test]
fn cli_moves_and_resets_the_drawn_anchor_across_reopen() {
    if carto_data::Database::open_in_memory().is_err() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("road.geojson");
    std::fs::write(&source, r#"{"type":"Feature","properties":{},"geometry":{"type":"LineString","coordinates":[[1,1],[8,1],[15,1]]}}"#).unwrap();
    let package = dir.path().join("road.bcarto");
    let p = path(&package);
    carto(&["new", p, "--crs", "EPSG:4326"]);
    carto(&["add", p, path(&source)]);
    let layer = carto(&["layers", p])[0]
        .split_whitespace()
        .last()
        .unwrap()
        .to_owned();
    let surface = serde_json::json!({"type":"map","width":320,"height":200});
    let inspect = |selector: Value| -> Value {
        let q = serde_json::json!({"surface":surface,"selector":selector});
        serde_json::from_str(
            &carto(&[
                "feature",
                "anchor",
                "inspect",
                p,
                "--request",
                &q.to_string(),
            ])
            .join("\n"),
        )
        .unwrap()
    };
    let current = || inspect(serde_json::json!({"type":"feature","key":"0","layer_id":layer}));
    let before = current();
    let source_nodes = before["source_display"]["coordinates"].as_array().unwrap();
    let first = source_nodes[1].as_array().unwrap();
    let new = [first[0].as_f64().unwrap(), first[1].as_f64().unwrap() - 35.];
    let request = |selected: &Value, action: Value| {
        let g = &selected["geometry"];
        serde_json::json!({
            "surface":surface, "layer_id":layer, "key":"0", "document_id":g["document_id"],
            "revision":g["revision"], "base_hash":g["base_hash"], "action":action
        })
        .to_string()
    };
    let move_it = request(
        &before,
        serde_json::json!({"type":"move","point":new,"vertex":1,"snap_radius":0}),
    );
    let edit = ["feature", "anchor", "edit", p, "--request", &move_it];
    carto(&edit);
    assert!(!run(&edit).status.success());
    let drawn =
        inspect(serde_json::json!({"type":"hit","point":new,"tolerance":2,"layer_id":layer}));
    assert_eq!(drawn["geometry"]["key"], "0");
    assert_eq!(
        before["geometry"]["source_path"],
        drawn["geometry"]["source_path"]
    );
    assert_eq!(
        before["geometry"]["base_hash"],
        drawn["geometry"]["base_hash"]
    );
    assert_eq!(drawn["source_display"], before["drawn_display"]);
    assert_ne!(drawn["source_display"], drawn["drawn_display"]);
    let reset = request(&drawn, serde_json::json!({"type":"reset"}));
    carto(&["feature", "anchor", "edit", p, "--request", &reset]);
    assert_eq!(before["drawn_display"], current()["drawn_display"]);
}
