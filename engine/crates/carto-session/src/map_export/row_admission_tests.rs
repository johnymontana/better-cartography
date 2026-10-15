//! Row parsing and symbol expansion have independent, unchanged allowances.
//! Exercise the real immutable export path without a DEM so failures identify
//! vector admission rather than unrelated source/provider work (#488).
use super::*;
use crate::{ExportSize, Session, SvgExportOptions};
use carto_core::{
    Crs, Layer, LayerKind, VectorSource, VectorStyle,
    display_list::{Group, Item},
};
use carto_data::Database;
use carto_terrain::TerrainReadControl;
use std::collections::BTreeSet;

const ROW_ALLOWANCE: u64 = 32 << 20;

fn control() -> MapExportControl {
    MapExportControl::from_terrain(TerrainReadControl::new(512 << 20).unwrap())
}

fn options() -> MapExportOptions {
    MapExportOptions {
        size: ExportSize::Page {
            width_mm: 160.,
            height_mm: 100.,
            dpi: 300.,
        },
        extent: None,
        format: MapExportFormat::Svg(SvgExportOptions {
            outline_text: false,
            ..Default::default()
        }),
        terrain_layer: None,
    }
}

fn labelled_style() -> VectorStyle {
    serde_json::from_value(serde_json::json!({
        "generalize": false,
        "rules": [
            {
                "name": "Index contours", "filter": "is_index",
                "symbol": {"layers": [
                    {"type": "stroke", "color": "#795d45", "width": 0.8},
                    {"type": "label", "text": {"sql": "CAST(display_elevation AS VARCHAR)"},
                     "size": 5, "color": "#604c3c", "placement": {"type": "line", "upright": true}}
                ]}
            },
            {
                "name": "Intermediate contours", "filter": "NOT is_index",
                "symbol": {"layers": [
                    {"type": "stroke", "color": "#94765c", "width": 0.35},
                    {"type": "label", "text": {"sql": "CAST(display_elevation AS VARCHAR)"},
                     "size": 5, "color": "#604c3c", "placement": {"type": "line", "upright": true}}
                ]}
            }
        ]
    }))
    .unwrap()
}

fn strokes(count: usize) -> VectorStyle {
    let layers = (0..count)
        .map(|_| serde_json::json!({"type": "stroke", "color": "#795d45", "width": 0.4}))
        .collect::<Vec<_>>();
    serde_json::from_value(serde_json::json!({
        "generalize": false,
        "rules": [{"name": "Repeated strokes", "symbol": {"layers": layers}}]
    }))
    .unwrap()
}

fn fixture(lines: u32, points: u32, style: VectorStyle) -> (Session, LayerId) {
    assert!(lines > 0 && points > 1);
    let db = Database::open_in_memory().unwrap();
    // Long, nearly straight contours with ordinary fractional coordinates.
    // Their encoded input is substantial but each visible path is modest.
    db.execute_batch(&format!(
        "CREATE TABLE contours(rowid BIGINT, display_elevation BIGINT, is_index BOOLEAN, geom GEOMETRY('EPSG:3857'));
         INSERT INTO contours
         SELECT i, 1000 + i * 100, i % 5 = 0,
                ST_MakeLine(list(ST_Point(
                    1.1234567890123 + 29.0123456789012 * j / {},
                    1.0234567890123 + 29.0123456789012 * i / {} + 0.00314159265359 * (j % 2)
                ) ORDER BY j))
         FROM range({lines}) AS contour_ids(i), range({points}) AS vertices(j) GROUP BY i;",
        points - 1,
        (lines - 1).max(1),
    ))
    .unwrap();
    let mut session = Session::new("Contour admission");
    session.project.crs = Crs::Epsg { code: 3857 };
    session.project.view.extent = Bbox::new(0., 0., 32., 32.);
    session.data.set(db.try_clone().unwrap());
    session.db = Some(db);
    let layer = Layer::new(
        "Contours",
        LayerKind::Vector {
            source: VectorSource::Table {
                table: "contours".into(),
                geometry_column: "geom".into(),
                crs: Crs::Epsg { code: 3857 },
                derived: None,
            },
            style,
            label_overrides: Default::default(),
        },
    );
    let id = layer.id;
    session.project.layers.push(layer);
    assert!(
        session
            .rename_layer(&id.to_string(), "Labelled contours")
            .unwrap()
    );
    assert!(session.undo_label().is_some());
    (session, id)
}

fn encoded_geometry(session: &Session) -> (u64, u64) {
    let rows = session
        .database()
        .unwrap()
        .query_json("SELECT sum(octet_length(encode(ST_AsGeoJSON(geom)))) AS total, max(octet_length(encode(ST_AsGeoJSON(geom)))) AS largest FROM contours")
        .unwrap();
    let values: serde_json::Value = serde_json::from_str(&rows[0]).unwrap();
    (
        values["total"].as_u64().unwrap(),
        values["largest"].as_u64().unwrap(),
    )
}

fn feature_output(
    group: &Group,
    layer: LayerId,
    paths: &mut BTreeSet<i64>,
    texts: &mut Vec<String>,
) {
    for item in &group.items {
        match item {
            Item::Group(group) => feature_output(group, layer, paths, texts),
            Item::Path(path) => {
                if let Some(feature) = path.feature.filter(|feature| feature.layer == layer) {
                    paths.insert(feature.feature_id);
                }
            }
            Item::Text(text) if text.feature.is_some_and(|feature| feature.layer == layer) => {
                texts.push(text.text.clone());
            }
            _ => {}
        }
    }
}

#[test]
fn labelled_contours_export_without_charging_symbol_copies_as_query_rows() {
    let (session, layer) = fixture(48, 128, labelled_style());
    let (encoded, largest) = encoded_geometry(&session);
    // Fixture condition, not the success oracle: the old duplicate estimate
    // refuses this input, while the original single-parser allowance fits.
    assert!(encoded * 192 > ROW_ALLOWANCE);
    assert!(encoded * 64 + 48 * 1024 < ROW_ALLOWANCE);
    assert!(largest < 1 << 20);
    let before = session.project_json().unwrap();
    let undo = session.undo_label().map(str::to_owned);
    let c = control();
    let prepared = session
        .capture_map_export(options(), &c)
        .unwrap()
        .prepare()
        .unwrap();
    let job = session.finish_map_export(prepared).unwrap();
    let reference = carto_render::scene::build_scene(
        session.database().unwrap(),
        session.project(),
        &job.layout.viewport(),
    )
    .unwrap();
    assert_eq!(
        job.scene, reference,
        "admission must not simplify or drop lines/labels"
    );
    let mut paths = BTreeSet::new();
    let mut texts = Vec::new();
    feature_output(&job.scene.root, layer, &mut paths, &mut texts);
    assert_eq!(paths, (0..48).collect());
    assert!(
        !texts.is_empty(),
        "the accepted scene must actually contain labels"
    );
    assert!(texts.iter().all(|text| {
        text.parse::<i64>()
            .is_ok_and(|n| (1000..=5700).contains(&n) && n % 100 == 0)
    }));
    let dir = tempfile::tempdir().unwrap();
    let output = dir.path().join("contours.svg");
    let result = job.run(&output, &mut |_| true);
    assert_eq!(
        result.publication.state,
        ExportCommitState::Committed,
        "{:?}",
        result.publication.diagnostic
    );
    let xml = std::fs::read_to_string(&output).unwrap();
    let svg = roxmltree::Document::parse(&xml).unwrap();
    assert!(
        svg.descendants()
            .filter(|node| node.has_tag_name("path"))
            .count()
            >= 48
    );
    assert!(svg.descendants().any(|node| node.has_tag_name("text")));
    assert_eq!(session.project_json().unwrap(), before);
    assert_eq!(session.undo_label(), undo.as_deref());
    drop(result);
    assert_eq!(c.terrain().used_bytes(), 0);
}

fn refusal_preserves(session: &Session, expected: &str, cancel_after_capture: bool) {
    let dir = tempfile::tempdir().unwrap();
    let output = dir.path().join("existing.svg");
    std::fs::write(&output, b"previous complete output").unwrap();
    let before = session.project_json().unwrap();
    let undo = session.undo_label().map(str::to_owned);
    let c = control();
    let capture = session.capture_map_export(options(), &c).unwrap();
    if cancel_after_capture {
        c.cancel();
    }
    let error = match capture.prepare() {
        Ok(_) => panic!("expected {expected} refusal"),
        Err(error) => error.to_string(),
    };
    assert!(error.contains(expected), "{error}");
    assert_eq!(c.terrain().used_bytes(), 0);
    assert_eq!(std::fs::read(&output).unwrap(), b"previous complete output");
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    assert_eq!(session.project_json().unwrap(), before);
    assert_eq!(session.undo_label(), undo.as_deref());
}

#[test]
fn generic_geometry_rows_still_refuse_at_the_original_allowance() {
    let (session, _) = fixture(48, 512, strokes(1));
    // GeometryCollection deliberately retains the conservative generic parser
    // allowance. Strict 2D lines have separate retained-storage/high-water
    // tests in carto-data; 64 times their total bytes is no longer their live
    // allocation bound.
    session.database().unwrap().execute_batch(
        "UPDATE contours SET geom = ST_GeomFromText('GEOMETRYCOLLECTION (' || ST_AsText(geom) || ', POINT (0.25 0.25))')",
    ).unwrap();
    let (encoded, largest) = encoded_geometry(&session);
    assert!(encoded * 64 > ROW_ALLOWANCE);
    assert!(largest < 1 << 20);
    refusal_preserves(&session, "admitted row/IR budget", false);
}

#[test]
fn oversized_single_geometry_still_refuses_before_parsing() {
    let (session, _) = fixture(1, 60_000, strokes(1));
    assert!(encoded_geometry(&session).1 > 1 << 20);
    refusal_preserves(&session, "export row value exceeds 1048576 bytes", false);
}

#[test]
fn many_symbols_refuse_in_the_separate_expansion_allowance() {
    let mut style = strokes(32);
    for layer in &mut style.rules[0].symbol.layers {
        if let carto_core::SymbolLayer::Stroke(stroke) = layer {
            stroke.smooth = 1;
        }
    }
    let (session, _) = fixture(1, 1200, style);
    assert!(encoded_geometry(&session).0 * 64 + 1024 < ROW_ALLOWANCE);
    // No row-side multiplication is needed to enforce 32 real path copies.
    refusal_preserves(&session, "admitted scene expansion budget", false);
}

#[test]
fn output_legacy_writers_refuse_actual_amplified_scene_before_publication() {
    use crate::capabilities::conformance::invoke_approved;
    use crate::{InvokeRequest, JobState, Outcome};
    let mut style = strokes(32);
    for layer in &mut style.rules[0].symbol.layers {
        if let carto_core::SymbolLayer::Stroke(stroke) = layer {
            stroke.smooth = 1;
        }
    }
    let (mut session, _) = fixture(1, 1200, style);
    assert!(
        encoded_geometry(&session).0 * 64 + 1024 < ROW_ALLOWANCE,
        "input rows fit; expansion is the independent refusal"
    );
    let before = session.project_json().unwrap();
    let revision = session.revision();
    let undo = session.undo_label().map(str::to_owned);
    let dir = tempfile::tempdir().unwrap();
    for (id, ext, mut args) in [
        (
            "export.raster.run",
            "png",
            serde_json::json!({"format":"png","page_width":160.,"page_height":100.,"dpi":300.}),
        ),
        (
            "export.svg.run",
            "svg",
            serde_json::json!({"width":454,"height":284,"dpi":300.,"size_attribute_unit":"pt"}),
        ),
    ] {
        let path = dir.path().join(format!("retained.{ext}"));
        std::fs::write(&path, b"prior published output").unwrap();
        args["path"] = serde_json::json!(path);
        let outcome = invoke_approved(&mut session, InvokeRequest::new(id, args));
        assert!(
            matches!(&outcome,Outcome::Failed {message} if message.contains("admitted scene expansion budget")),
            "{}",
            outcome.to_json()
        );
        assert_eq!(std::fs::read(&path).unwrap(), b"prior published output");
        assert_eq!(
            session
                .jobs()
                .list()
                .into_iter()
                .find(|job| job.operation_id.as_deref() == Some(id))
                .unwrap()
                .state,
            JobState::Failed
        );
        assert_eq!(session.project_json().unwrap(), before);
        assert_eq!(session.revision(), revision);
        assert_eq!(session.undo_label(), undo.as_deref());
    }
}

#[test]
fn output_legacy_svg_refuses_xml_amplification_through_the_existing_writer() {
    use crate::capabilities::conformance::invoke_approved;
    use crate::{InvokeRequest, Outcome};
    let (mut session, _) = fixture(1, 5000, strokes(32));
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("retained.svg");
    std::fs::write(&path, b"prior SVG").unwrap();
    let before = session.project_json().unwrap();
    let outcome = invoke_approved(
        &mut session,
        InvokeRequest::new(
            "export.svg.run",
            serde_json::json!({"path":path,"width":512,"height":512,"size_attribute_unit":"pt"}),
        ),
    );
    assert!(
        matches!(&outcome,Outcome::Failed {message} if message.contains("SVG item/definition serialization")),
        "{}",
        outcome.to_json()
    );
    assert_eq!(std::fs::read(path).unwrap(), b"prior SVG");
    assert_eq!(session.project_json().unwrap(), before);
}

#[test]
fn output_legacy_svg_retains_small_workspace_until_actual_write_and_releases_on_failure() {
    let (session, _) = fixture(1, 2, strokes(1));
    let job = session
        .prepare_svg_export(48, 32, &SvgExportOptions::default())
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("small.svg");
    let budget = carto_terrain::TerrainMemoryBudget::new(8 << 20, u64::MAX).unwrap();
    let control = budget.control();
    let pressure = control.reserve_bytes(4 << 20).unwrap();
    let mut steps = 0;
    let (result, publication) = job.run_staged_admitted(
        &path,
        &mut |_| {
            steps += 1;
            assert!(budget.used_bytes() > pressure.bytes());
            assert!(budget.used_bytes() < pressure.bytes() + (3 << 20));
            true
        },
        None,
        Some(&control),
    );
    result.unwrap();
    assert_eq!(publication.unwrap().state, ExportCommitState::Committed);
    assert_eq!(
        steps, 2,
        "workspace lives before and after actual SVG write"
    );
    assert!(std::fs::read_to_string(&path).unwrap().contains("<svg"));
    assert_eq!(budget.used_bytes(), pressure.bytes());
    drop(pressure);
    assert_eq!(budget.used_bytes(), 0);

    let prior = std::fs::read(&path).unwrap();
    let small = carto_terrain::TerrainMemoryBudget::new(1 << 20, u64::MAX).unwrap();
    let (result, publication) = job.run_staged_admitted(
        &path,
        &mut |_| panic!("no growth admitted"),
        None,
        Some(&small.control()),
    );
    assert!(
        result
            .unwrap_err()
            .to_string()
            .contains("memory budget exceeded")
    );
    assert!(publication.is_none());
    assert_eq!(std::fs::read(&path).unwrap(), prior);
    assert_eq!(small.used_bytes(), 0);

    let (result, publication) =
        job.run_staged_admitted(&path, &mut |_| false, None, Some(&control));
    assert!(matches!(result, Err(SessionError::Cancelled)));
    assert!(publication.is_none());
    assert_eq!(std::fs::read(path).unwrap(), prior);
    assert_eq!(budget.used_bytes(), 0, "cancelled XML owners released");
}

#[test]
fn output_tiny_legacy_preview_admits_actual_ir_and_retains_only_live_owners_under_pressure() {
    let (session, _) = fixture(1, 2, strokes(1));
    let before = session.project_json().unwrap();
    let jobs = session.jobs().list();
    let options = MapExportOptions::from(crate::RasterExportOptions {
        size: ExportSize::Pixels {
            width: 32,
            height: 32,
            dpi: 72.,
        },
        ..Default::default()
    });
    let budget = carto_terrain::TerrainMemoryBudget::new(64 << 20, u64::MAX).unwrap();
    let pressure = budget.control().reserve_bytes(16 << 20).unwrap();
    let c = MapExportControl::from_terrain(budget.control());
    let prepared = session
        .capture_map_preview(options, &c)
        .unwrap()
        .prepare()
        .unwrap();
    assert!(budget.used_bytes() >= pressure.bytes() + (2 << 20));
    assert!(
        budget.used_bytes() < pressure.bytes() + (8 << 20),
        "tiny IR never claims its full 64 MiB maximum"
    );
    let preview = session
        .finish_map_preview(prepared)
        .unwrap()
        .render_preview()
        .unwrap();
    assert!(!preview.png().unwrap().is_empty());
    assert_eq!(
        budget.used_bytes(),
        pressure.bytes() + (32 << 20),
        "IR and working owners released; actual transport remains live"
    );
    drop(preview);
    assert_eq!(budget.used_bytes(), pressure.bytes());
    drop(pressure);
    assert_eq!(budget.used_bytes(), 0);

    let stopped = MapExportControl::from_terrain(budget.control());
    let prepared = session
        .capture_map_preview(options, &stopped)
        .unwrap()
        .prepare()
        .unwrap();
    assert!(budget.used_bytes() >= (2 << 20));
    stopped.cancel();
    assert!(matches!(
        session.finish_map_preview(prepared),
        Err(SessionError::Terrain(
            carto_terrain::TerrainReadError::Cancelled
        ))
    ));
    assert_eq!(
        budget.used_bytes(),
        0,
        "cancelled prepared IR releases its grants"
    );

    let small = carto_terrain::TerrainMemoryBudget::new(1 << 20, u64::MAX).unwrap();
    let c = MapExportControl::from_terrain(small.control());
    let error = session
        .capture_map_preview(options, &c)
        .and_then(|capture| capture.prepare())
        .err()
        .expect("insufficient capture or preparation workspace is refused");
    assert!(
        error.to_string().contains("memory budget exceeded"),
        "{error}"
    );
    assert_eq!(small.used_bytes(), 0);
    assert_eq!(session.project_json().unwrap(), before);
    assert_eq!(
        session.jobs().list(),
        jobs,
        "preview pressure never makes a synthetic job"
    );
}

#[test]
fn symbol_count_and_cancelled_capture_remain_guarded() {
    let (session, _) = fixture(1, 2, strokes(33));
    refusal_preserves(&session, "at most 32 symbol layers", false);
    let (session, _) = fixture(48, 128, labelled_style());
    refusal_preserves(&session, "cancel", true);
}
