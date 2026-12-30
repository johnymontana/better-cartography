//! Session behaviour of feature overrides (#876): key resolution (catalog
//! key or rowid), refusals, one undo step per edit, save and reopen, and
//! the Natural Earth acceptance (Italy red in the export, its geometry
//! unchanged), which skips without `make fixtures`.

use std::path::Path;

use carto_core::LayerSource;
use serde_json::json;

use super::*;
use crate::Session;

const SQUARES: &str = r#"{"type":"FeatureCollection","features":[
  {"type":"Feature","properties":{"code":"A"},"geometry":{"type":"Polygon","coordinates":[[[0,0],[4,0],[4,4],[0,4],[0,0]]]}},
  {"type":"Feature","properties":{"code":"B"},"geometry":{"type":"Polygon","coordinates":[[[6,0],[10,0],[10,4],[6,4],[6,0]]]}},
  {"type":"Feature","properties":{"code":"B"},"geometry":{"type":"Polygon","coordinates":[[[12,0],[16,0],[16,4],[12,4],[12,0]]]}}
]}"#;

/// A catalog source record whose feature key is `column`.
pub(crate) fn keyed_source(column: &str) -> LayerSource {
    LayerSource::Catalog {
        snapshot: json!({
            "dataset_id": "fixture.squares", "provider_id": "fixture",
            "release": {"id": "unpinned", "pinned": false}, "plan_id": "plan",
            "requested_area": {"kind": {"kind": "map_extent"},
                "bounds": {"west": 0.0, "south": 0.0, "east": 16.0, "north": 4.0},
                "crs": "EPSG:4326", "axis_order": "lon_lat", "source_crs": "EPSG:4326",
                "source_extent": {"min_x": 0.0, "min_y": 0.0, "max_x": 16.0, "max_y": 4.0},
                "frozen_at_revision": 0},
            "delivered_area": null, "requested_detail": null, "delivered_detail": null,
            "delivered_count": 3, "completeness": {"kind": "complete"},
            "resolved_assets": [], "transformations": [],
            "feature_key": {"column": column, "scope": "dataset", "stability": "stable"},
            "licence": {"status": "known", "restrictions": []}, "attribution": null,
            "retrieved_on": "2026-10-31", "credential": {"kind": "none"}
        }),
    }
}

/// Three squares, A, B and B (`code`), as an imported layer.
fn squares() -> (Session, tempfile::TempDir, String) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("squares.geojson");
    std::fs::write(&path, SQUARES).unwrap();
    let mut s = Session::new("Squares");
    let id = s.import_vector(&path, None).unwrap().id;
    (s, dir, id)
}

fn spatial() -> bool {
    match carto_data::Database::open_in_memory() {
        Ok(_) => true,
        Err(e) => {
            eprintln!("skipped: spatial extension unavailable ({e})");
            false
        }
    }
}

fn red() -> FeatureOverridePatch {
    FeatureOverridePatch {
        fill: Some(Color::rgb(0xcc, 0, 0)),
        ..FeatureOverridePatch::default()
    }
}

fn problem_of(e: SessionError) -> (String, String) {
    match e {
        SessionError::Validation(p) => (p[0].path.clone(), p[0].message.clone()),
        other => panic!("not a validation error: {other}"),
    }
}

/// Without a catalog key the overrides are keyed by rowid, with a warning;
/// with one the key is the column's value, kept with the overrides even if
/// the source record goes away.
#[test]
fn keys_are_the_catalog_key_or_the_rowid_with_a_warning() {
    if !spatial() {
        return;
    }
    let (mut s, _dir, id) = squares();
    let edit = s.feature_override_set(&id, "0", None, red()).unwrap();
    assert!(edit.changed);
    assert_eq!(edit.key_column, None);
    assert!(
        edit.warnings[0].contains("keyed by rowid"),
        "{:?}",
        edit.warnings
    );
    let (path, message) = problem_of(s.feature_override_set(&id, "A", None, red()).unwrap_err());
    assert_eq!(path, "/key");
    assert!(message.contains("not a rowid"), "{message}");
    s.undo().unwrap();

    let lid: LayerId = id.parse().unwrap();
    s.project.layer_mut(lid).unwrap().source = Some(keyed_source("code"));
    let edit = s.feature_override_set(&id, "A", None, red()).unwrap();
    assert_eq!(edit.key_column.as_deref(), Some("code"));
    assert!(edit.warnings.is_empty(), "{:?}", edit.warnings);
    let (path, message) = problem_of(s.feature_override_set(&id, "B", None, red()).unwrap_err());
    assert_eq!(path, "/key");
    assert!(message.contains("2 features have code “B”"), "{message}");
    let (path, message) = problem_of(s.feature_override_set(&id, "Z", None, red()).unwrap_err());
    assert_eq!(
        (path.as_str(), message.as_str()),
        ("/key", "no feature has code “Z”")
    );
    // The key column stays with the overrides.
    s.project.layer_mut(lid).unwrap().source = None;
    let report = s.feature_override_get(&id, "A", None).unwrap();
    assert_eq!(report.key_column.as_deref(), Some("code"));
    assert_eq!(report.rowid, Some(0));
    // A catalog key the table does not have falls back to rowid.
    let (mut s, _dir, id) = squares();
    let lid: LayerId = id.parse().unwrap();
    s.project.layer_mut(lid).unwrap().source = Some(keyed_source("NE_ID"));
    let edit = s.feature_override_set(&id, "1", None, red()).unwrap();
    assert_eq!(edit.key_column, None);
    assert!(
        edit.warnings[0].contains("“NE_ID” is not in"),
        "{:?}",
        edit.warnings
    );
}

/// Set, merge, clear and remove are each one undo step; an edit that
/// changes nothing records nothing; the report names each field's origin.
#[test]
fn edits_are_single_undo_steps_and_get_reports_origins() {
    if !spatial() {
        return;
    }
    let (mut s, _dir, id) = squares();
    let base = s.project.clone();
    let rule = s.feature_override_get(&id, "0", None).unwrap();
    assert_eq!(rule.fields.fill.origin, FeatureOverrideOrigin::Rule);
    let rule_fill = rule.fields.fill.value;
    assert!(rule_fill.is_some());
    assert!(!rule.fields.hidden.value);
    assert_eq!(rule.rule.as_deref().map(str::is_empty), Some(false));
    let revision = s.revision();
    s.feature_override_set(&id, "0", None, red()).unwrap();
    assert_eq!(s.revision(), revision + 1);
    assert_eq!(s.undo_label(), Some("Override feature"));
    let again = s.feature_override_set(&id, "0", None, red()).unwrap();
    assert!(!again.changed);
    assert_eq!(
        s.revision(),
        revision + 1,
        "an unchanged edit records nothing"
    );
    let moved = FeatureOverridePatch {
        offset_pt: Some([2.0, -1.5]),
        ..FeatureOverridePatch::default()
    };
    let edit = s.feature_override_set(&id, "0", None, moved).unwrap();
    let o = edit.feature_override.unwrap();
    assert_eq!(
        (o.fill, o.offset_pt),
        (Some(Color::rgb(0xcc, 0, 0)), Some([2.0, -1.5]))
    );
    let report = s.feature_override_get(&id, "0", None).unwrap();
    assert_eq!(report.fields.fill.value, Some(Color::rgb(0xcc, 0, 0)));
    assert_eq!(report.fields.fill.origin, FeatureOverrideOrigin::Layer);
    assert_eq!(report.fields.stroke.origin, FeatureOverrideOrigin::Rule);
    assert_eq!(report.fields.offset_pt.value, [2.0, -1.5]);
    let clear = FeatureOverridePatch {
        clear: vec![FeatureOverrideField::OffsetPt],
        ..FeatureOverridePatch::default()
    };
    s.feature_override_set(&id, "0", None, clear).unwrap();
    let both = FeatureOverridePatch {
        clear: vec![FeatureOverrideField::Fill],
        ..red()
    };
    let (path, _) = problem_of(s.feature_override_set(&id, "0", None, both).unwrap_err());
    assert_eq!(path, "/clear");
    let far = FeatureOverridePatch {
        offset_pt: Some([0.0, 1e9]),
        ..FeatureOverridePatch::default()
    };
    let (path, _) = problem_of(s.feature_override_set(&id, "0", None, far).unwrap_err());
    assert_eq!(path, "/offset_pt");
    let removed = s.feature_override_remove(&id, "0", None).unwrap();
    assert!(removed.changed && removed.feature_override.is_none());
    assert_eq!(s.undo_label(), Some("Reset feature"));
    assert!(!s.feature_override_remove(&id, "0", None).unwrap().changed);
    let back = s.feature_override_get(&id, "0", None).unwrap();
    assert_eq!(back.fields.fill.value, rule_fill);
    assert_eq!(back.fields.fill.origin, FeatureOverrideOrigin::Rule);
    let content = |p: &carto_core::Project| carto_core::Project {
        revision: 0,
        ..p.clone()
    };
    for _ in 0..4 {
        s.undo().unwrap();
    }
    assert_eq!(content(&s.project), content(&base), "undone exactly");
    for _ in 0..4 {
        s.redo().unwrap();
    }
    assert!(
        s.project
            .layer(id.parse().unwrap())
            .unwrap()
            .feature_overrides
            .is_empty()
    );
}

/// A frame-local override needs an existing map frame, lists under its
/// scope, reports `frame` origins over the layer's, and survives a save and
/// reopen with the layer-wide one; a locked layer refuses every edit.
#[test]
fn frame_scope_locks_and_reopen() {
    if !spatial() {
        return;
    }
    let (mut s, dir, id) = squares();
    let page = s
        .add_page(crate::PageSpec {
            name: None,
            size_pt: carto_core::art::PageSize::A4.size_pt(false),
            margins_pt: None,
            bleed_pt: None,
            index: None,
        })
        .unwrap()
        .id
        .to_string();
    let frame: crate::FrameSpec = serde_json::from_value(json!({
        "at_pt": [20.0, 20.0], "size_pt": [288.0, 216.0],
        "center": [8.0, 2.0], "scale_denominator": 50000000.0
    }))
    .unwrap();
    let frame = s.add_frame(&page, frame).unwrap().node.id.to_string();
    let missing = "00000000-0000-0000-0000-000000000000";
    assert!(matches!(
        s.feature_override_set(&id, "0", Some(missing), red()),
        Err(SessionError::ArtNotFound(_))
    ));
    s.feature_override_set(&id, "0", None, red()).unwrap();
    let blue = FeatureOverridePatch {
        fill: Some(Color::rgb(0, 0, 0xff)),
        hidden: Some(true),
        ..FeatureOverridePatch::default()
    };
    let edit = s
        .feature_override_set(&id, "0", Some(&frame), blue)
        .unwrap();
    assert_eq!(edit.scope, format!("frame:{frame}"));
    let report = s.feature_override_get(&id, "0", Some(&frame)).unwrap();
    assert_eq!(report.fields.fill.origin, FeatureOverrideOrigin::Frame);
    assert_eq!(report.fields.hidden.origin, FeatureOverrideOrigin::Frame);
    assert!(report.fields.hidden.value);
    assert!(report.scale_denominator > 0.0);
    let layer_wide = s.feature_override_get(&id, "0", None).unwrap();
    assert_eq!(layer_wide.fields.fill.origin, FeatureOverrideOrigin::Layer);
    assert!(!layer_wide.fields.hidden.value);
    let list = s.feature_override_list(&id).unwrap();
    let scopes: Vec<_> = list.overrides.iter().map(|e| e.scope.clone()).collect();
    assert_eq!(scopes, ["layer".to_string(), format!("frame:{frame}")]);

    let package = dir.path().join("squares.bcarto");
    s.save_package(&package).unwrap();
    let reopened = Session::open_package(&package).unwrap();
    assert_eq!(reopened.feature_override_list(&id).unwrap(), list);

    s.set_layer_locked(&id, true).unwrap();
    let revision = s.revision();
    assert!(matches!(
        s.feature_override_set(&id, "1", None, red()),
        Err(SessionError::Locked(_))
    ));
    assert!(matches!(
        s.feature_override_remove(&id, "0", None),
        Err(SessionError::Locked(_))
    ));
    assert_eq!(s.revision(), revision);
    s.feature_override_get(&id, "0", None).unwrap();
}

/// The acceptance on Natural Earth (#876): Italy, keyed by its catalog
/// key NE_ID, exports red; its geometry is byte-identical; removing the
/// override gives the rule colour back; undo, redo, save and reopen
/// round-trip. Skipped without `make fixtures`.
#[test]
fn natural_earth_italy_exports_red_without_changing_its_geometry() {
    let file = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../testdata/natural-earth/ne_110m_admin_0_countries.geojson");
    if !file.exists() || !spatial() {
        eprintln!(
            "skipped natural_earth_italy_exports_red_without_changing_its_geometry: run `make fixtures`"
        );
        return;
    }
    let mut s = Session::new("Italy");
    let id = s.import_vector(&file, None).unwrap().id;
    let lid: LayerId = id.parse().unwrap();
    s.project.layer_mut(lid).unwrap().source = Some(keyed_source("NE_ID"));
    s.set_crs("EPSG:4326").unwrap();
    s.set_view_extent(carto_core::Bbox::new(6.0, 36.0, 19.0, 49.0))
        .unwrap();
    let sql = |s: &Session, q: &str| -> serde_json::Value {
        let rows = s.database().unwrap().query_json(q).unwrap();
        serde_json::from_str(&rows[0]).unwrap()
    };
    let italy = sql(
        &s,
        "SELECT rowid, CAST(NE_ID AS VARCHAR) AS key, md5(CAST(ST_AsWKB(geom) AS VARCHAR)) AS g \
         FROM ne_110m_admin_0_countries WHERE ADM0_A3 = 'ITA'",
    );
    let key = italy["key"].as_str().unwrap().to_string();
    // Central Italy (12.5° E, 42.8° N) in a 200 × 200 px export of 6–19° E,
    // 36–49° N.
    let pixel = |s: &Session| {
        let png = s.render_png(200, 200).unwrap();
        let mut reader = png::Decoder::new(std::io::Cursor::new(png))
            .read_info()
            .unwrap();
        let mut buf = vec![0; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut buf).unwrap();
        let channels = info.color_type.samples();
        let (x, y) = (100usize, 95usize);
        let i = (y * info.width as usize + x) * channels;
        [buf[i], buf[i + 1], buf[i + 2]]
    };
    let before = pixel(&s);
    assert_ne!(before, [0xcc, 0, 0]);
    let edit = s.feature_override_set(&id, &key, None, red()).unwrap();
    assert_eq!(edit.key_column.as_deref(), Some("NE_ID"));
    assert_eq!(pixel(&s), [0xcc, 0, 0], "Italy exports red");
    let after = sql(
        &s,
        "SELECT rowid, CAST(NE_ID AS VARCHAR) AS key, md5(CAST(ST_AsWKB(geom) AS VARCHAR)) AS g \
         FROM ne_110m_admin_0_countries WHERE ADM0_A3 = 'ITA'",
    );
    assert_eq!(
        after, italy,
        "the source row and its geometry are unchanged"
    );
    let report = s.feature_override_get(&id, &key, None).unwrap();
    assert_eq!(report.fields.fill.origin, FeatureOverrideOrigin::Layer);
    assert_eq!(report.rowid, italy["rowid"].as_i64());
    s.feature_override_remove(&id, &key, None).unwrap();
    assert_eq!(pixel(&s), before, "the rule colour is back");
    s.undo().unwrap();
    assert_eq!(pixel(&s), [0xcc, 0, 0], "undo restores the override");
    s.undo().unwrap();
    assert_eq!(pixel(&s), before);
    s.redo().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("italy.bcarto");
    s.save_package(&package).unwrap();
    let reopened = Session::open_package(&package).unwrap();
    assert_eq!(
        pixel(&reopened),
        [0xcc, 0, 0],
        "reopened, Italy is still red"
    );
    assert_eq!(
        reopened.feature_override_list(&id).unwrap(),
        s.feature_override_list(&id).unwrap()
    );
}

/// A map frame on a new A4 page of `s`, over the squares.
fn add_frame(s: &mut Session) -> String {
    let page = s
        .add_page(crate::PageSpec {
            name: None,
            size_pt: carto_core::art::PageSize::A4.size_pt(false),
            margins_pt: None,
            bleed_pt: None,
            index: None,
        })
        .unwrap()
        .id
        .to_string();
    let frame: crate::FrameSpec = serde_json::from_value(json!({
        "at_pt": [20.0, 20.0], "size_pt": [288.0, 216.0],
        "center": [8.0, 2.0], "scale_denominator": 50000000.0
    }))
    .unwrap();
    s.add_frame(&page, frame).unwrap().node.id.to_string()
}

/// A layer that holds the most overrides refuses one more at `/key`, with
/// nothing recorded, so no accepted edit leaves a document that cannot be
/// saved; an existing override can still be changed and removed, after
/// which a new key fits again.
#[test]
fn a_full_layer_refuses_a_new_override() {
    if !spatial() {
        return;
    }
    let (mut s, dir, id) = squares();
    let lid: LayerId = id.parse().unwrap();
    s.feature_override_set(&id, "0", None, red()).unwrap();
    // Fill the rest with keys of features that do not exist (yet).
    let o = &mut s.project.layer_mut(lid).unwrap().feature_overrides;
    let stored = o.layer["0"].clone();
    for i in 100..100 + MAX_FEATURE_OVERRIDES - 1 {
        o.layer.insert(i.to_string(), stored.clone());
    }
    assert_eq!(o.len(), MAX_FEATURE_OVERRIDES);
    let revision = s.revision();
    let (path, message) = problem_of(s.feature_override_set(&id, "1", None, red()).unwrap_err());
    assert_eq!(path, "/key");
    assert!(message.contains("already holds 10000"), "{message}");
    assert_eq!(s.revision(), revision);
    let frame = add_frame(&mut s);
    let revision = s.revision();
    let (path, _) = problem_of(
        s.feature_override_set(&id, "0", Some(&frame), red())
            .unwrap_err(),
    );
    assert_eq!(path, "/key", "the cap counts every scope");
    assert_eq!(s.revision(), revision);
    // The document still saves.
    s.save_package(&dir.path().join("full.bcarto")).unwrap();
    // An existing key may change, and a removal makes room.
    let hide = FeatureOverridePatch {
        hidden: Some(true),
        ..FeatureOverridePatch::default()
    };
    assert!(
        s.feature_override_set(&id, "0", None, hide)
            .unwrap()
            .changed
    );
    assert!(s.feature_override_remove(&id, "100", None).unwrap().changed);
    assert!(
        s.feature_override_set(&id, "1", None, red())
            .unwrap()
            .changed
    );
}

/// A stored override stays removable when its frame is deleted or the
/// layer's table loses its key column: one undo step each, and the layer's
/// key column goes with its last override, so a set starts again with the
/// source's key.
#[test]
fn stale_overrides_can_be_removed() {
    if !spatial() {
        return;
    }
    let (mut s, _dir, id) = squares();
    let lid: LayerId = id.parse().unwrap();
    s.project.layer_mut(lid).unwrap().source = Some(keyed_source("code"));
    let frame = add_frame(&mut s);
    s.feature_override_set(&id, "A", None, red()).unwrap();
    s.feature_override_set(&id, "A", Some(&frame), red())
        .unwrap();
    s.remove_art(&[&frame]).unwrap();
    let list = s.feature_override_list(&id).unwrap();
    assert_eq!(list.overrides[1].scope, format!("frame:{frame}"));
    // Nothing new can be set in the deleted frame.
    assert!(matches!(
        s.feature_override_set(&id, "A", Some(&frame), red()),
        Err(SessionError::ArtNotFound(_))
    ));
    let revision = s.revision();
    let edit = s.feature_override_remove(&id, "A", Some(&frame)).unwrap();
    assert!(edit.changed);
    assert_eq!(edit.feature_override, None);
    assert_eq!(s.revision(), revision + 1);
    assert_eq!(s.undo_label(), Some("Reset feature"));
    assert_eq!(s.feature_override_list(&id).unwrap().overrides.len(), 1);
    // A key the deleted frame never held is still refused as before.
    assert!(matches!(
        s.feature_override_remove(&id, "B", Some(&frame)),
        Err(SessionError::ArtNotFound(_))
    ));

    // The key column leaves the table: the layer-wide override is stuck
    // for a set, and removable.
    // (As after a refresh or `carto sql` that drops or renames it.)
    s.project
        .layer_mut(lid)
        .unwrap()
        .feature_overrides
        .key_column = Some("gone".into());
    let (path, message) = problem_of(s.feature_override_set(&id, "A", None, red()).unwrap_err());
    assert_eq!(path, "/layer_id");
    assert!(message.contains("remove them to start again"), "{message}");
    let edit = s.feature_override_remove(&id, "A", None).unwrap();
    assert!(edit.changed);
    assert_eq!(edit.key_column.as_deref(), Some("gone"));
    let overrides = &s.project.layer(lid).unwrap().feature_overrides;
    assert!(overrides.is_empty());
    assert_eq!(overrides.key_column, None);
    // With none left, the layer starts again, keyed by its source's key.
    let edit = s.feature_override_set(&id, "A", None, red()).unwrap();
    assert!(edit.changed);
    assert_eq!(edit.key_column.as_deref(), Some("code"));
}

/// A locked frame, or one in a locked group, refuses a set and a removal
/// of its own overrides, as `art.frame_override.set` does; the layer-wide
/// scope and reads are unaffected.
#[test]
fn a_locked_frame_refuses_its_overrides() {
    if !spatial() {
        return;
    }
    let (mut s, _dir, id) = squares();
    let frame = add_frame(&mut s);
    s.feature_override_set(&id, "0", Some(&frame), red())
        .unwrap();
    s.set_art_locked(&frame, true).unwrap();
    let revision = s.revision();
    assert!(matches!(
        s.feature_override_set(&id, "1", Some(&frame), red()),
        Err(SessionError::Locked(_))
    ));
    assert!(matches!(
        s.feature_override_remove(&id, "0", Some(&frame)),
        Err(SessionError::Locked(_))
    ));
    assert!(matches!(
        s.feature_override_remove(&id, "1", Some(&frame)),
        Err(SessionError::Locked(_))
    ));
    assert_eq!(s.revision(), revision);
    s.feature_override_get(&id, "0", Some(&frame)).unwrap();
    assert!(
        s.feature_override_set(&id, "0", None, red())
            .unwrap()
            .changed
    );
    s.set_art_locked(&frame, false).unwrap();
    assert!(
        s.feature_override_remove(&id, "0", Some(&frame))
            .unwrap()
            .changed
    );
}

#[test]
fn representation_geometry_is_source_linked_reversible_and_scoped() {
    if !spatial() {
        return;
    }
    let (mut s, dir, id) = squares();
    let lid: LayerId = id.parse().unwrap();
    s.project.layer_mut(lid).unwrap().source = Some(keyed_source("code"));
    s.set_crs("EPSG:4326").unwrap();
    s.set_view_extent(carto_core::Bbox::new(20., 0., 24., 4.))
        .unwrap();
    s.feature_override_set(&id, "A", None, red()).unwrap();
    let before = s.feature_geometry_get(&id, "A", None).unwrap();
    let move_to = |x: f64| {
        carto_core::feature_override::SourcePath::Polygon(vec![vec![
            [x, 0.],
            [x + 4., 0.],
            [x + 4., 4.],
            [x, 4.],
            [x, 0.],
        ]])
    };
    let edit = FeatureGeometryEdit {
        document_id: before.document_id.clone(),
        revision: before.revision,
        base_hash: before.base_hash.clone(),
        path: Some(move_to(20.)),
    };
    let pixels = |s: &Session| {
        let png = s.render_png(48, 48).unwrap();
        let mut reader = png::Decoder::new(std::io::Cursor::new(png))
            .read_info()
            .unwrap();
        let mut b = vec![0; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut b).unwrap();
        let i = (24 * 48 + 24) * info.color_type.samples();
        [b[i], b[i + 1], b[i + 2]]
    };
    assert_ne!(pixels(&s), [204, 0, 0]);
    let bad = FeatureGeometryEdit {
        base_hash: "0".repeat(64),
        ..edit.clone()
    };
    assert!(s.feature_geometry_edit(&id, "A", None, bad).is_err());
    s.feature_geometry_edit(&id, "A", None, edit.clone())
        .unwrap();
    assert_eq!(s.project.schema_version, 12);
    assert_eq!(
        pixels(&s),
        [204, 0, 0],
        "moved into the viewport from an offscreen source"
    );
    assert!(
        s.feature_geometry_edit(&id, "A", None, edit.clone())
            .is_err(),
        "stale revision"
    );
    let after = s.feature_geometry_get(&id, "A", None).unwrap();
    assert_eq!(
        (after.base_hash, after.source_path),
        (before.base_hash, before.source_path)
    );
    assert_eq!(after.representation.unwrap().path, move_to(20.));
    s.undo().unwrap();
    assert_eq!(s.project.schema_version, 6);
    assert_ne!(pixels(&s), [204, 0, 0]);
    s.redo().unwrap();
    assert_eq!(pixels(&s), [204, 0, 0]);
    let frame = add_frame(&mut s);
    let fedit = FeatureGeometryEdit {
        revision: s.revision(),
        path: Some(move_to(30.)),
        ..edit.clone()
    };
    s.feature_geometry_edit(&id, "A", Some(&frame), fedit)
        .unwrap();
    assert_eq!(
        s.feature_geometry_get(&id, "A", None)
            .unwrap()
            .representation
            .unwrap()
            .path,
        move_to(20.)
    );
    let package = dir.path().join("edited.bcarto");
    s.save_package(&package).unwrap();
    let manifest: serde_json::Value =
        serde_json::from_slice(&std::fs::read(package.join("manifest.json")).unwrap()).unwrap();
    assert_eq!(manifest["schema_version"], 12);
    let mut reopened = Session::open_package(&package).unwrap();
    assert_eq!(pixels(&reopened), [204, 0, 0]);
    assert_eq!(
        reopened
            .feature_geometry_get(&id, "A", Some(&frame))
            .unwrap()
            .representation
            .unwrap()
            .path,
        move_to(30.)
    );
    let reset = FeatureGeometryEdit {
        revision: reopened.revision(),
        path: None,
        ..edit
    };
    reopened
        .feature_geometry_edit(&id, "A", Some(&frame), reset)
        .unwrap();
    assert_eq!(
        reopened
            .feature_geometry_get(&id, "A", Some(&frame))
            .unwrap()
            .origin,
        "layer"
    );
    let mut json: serde_json::Value =
        serde_json::from_str(&reopened.project_json().unwrap()).unwrap();
    for forged in [6, 7, 8, 9, 10, 11, 13] {
        json["schema_version"] = forged.into();
        assert!(serde_json::from_value::<carto_core::Project>(json.clone()).is_err());
    }
}

#[test]
fn representation_preserves_untouched_double_precision_projected_nodes() {
    if !spatial() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("utm.geojson");
    let x = 500000.00000000006_f64;
    let y = 5000000.000000001_f64;
    let content = json!({"type":"FeatureCollection","crs":{"type":"name","properties":{"name":"EPSG:32612"}},
      "features":[{"type":"Feature","properties":{},"geometry":{"type":"LineString","coordinates":[[x,y],[x+8.,y+9.]]}}]});
    std::fs::write(&path, serde_json::to_vec(&content).unwrap()).unwrap();
    let mut s = Session::new("Precision");
    let layer = s.import_vector(&path, None).unwrap().id;
    let before = s.feature_geometry_inspect_row(&layer, 0, None).unwrap();
    assert_eq!(before.crs.to_auth_string(), "EPSG:32612");
    let carto_core::feature_override::SourcePath::LineString(mut points) =
        before.source_path.clone()
    else {
        panic!("expected a line")
    };
    assert_eq!(points[0].map(f64::to_bits), [x, y].map(f64::to_bits));
    points[1][0] += 0.000000001;
    let edit = FeatureGeometryEdit {
        document_id: before.document_id,
        revision: before.revision,
        base_hash: before.base_hash.clone(),
        path: Some(carto_core::feature_override::SourcePath::LineString(
            points.clone(),
        )),
    };
    s.feature_geometry_edit(&layer, "0", None, edit).unwrap();
    let package = dir.path().join("precision.bcarto");
    s.save_package(&package).unwrap();
    let reopened = Session::open_package(&package).unwrap();
    let report = reopened.feature_geometry_get(&layer, "0", None).unwrap();
    let g = report.representation.unwrap().path;
    assert_eq!(report.base_hash, before.base_hash);
    let geo = carto_data::quote_literal(&serde_json::to_string(&g).unwrap());
    let sql = format!(
        "SELECT ST_AsWKB(ST_PointN(geom, 1)) = ST_AsWKB(ST_PointN(ST_GeomFromGeoJSON({geo}), 1)) AS same, ST_AsWKB(ST_PointN(geom, 2)) != ST_AsWKB(ST_PointN(ST_GeomFromGeoJSON({geo}), 2)) AS changed FROM utm"
    );
    let rows = reopened.database().unwrap().query_json(&sql).unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&rows[0]).unwrap(),
        json!({"same":true,"changed":true})
    );
}

#[test]
fn a_returned_rowid_cannot_consume_an_unidentifiable_parked_path() {
    use carto_core::feature_override::{
        FeatureOverrideConflict, FeatureOverrideConflictReason, GeometryOverride, SourcePath,
    };
    if !spatial() {
        return;
    }
    let (mut session, dir, id) = squares();
    let old = session.feature_geometry_get(&id, "0", None).unwrap();
    let scope = FeatureScope::Layer;
    let conflict = FeatureOverrideConflict {
        scope,
        key: "0".into(),
        reason: FeatureOverrideConflictReason::Orphaned,
        from_release: "old".into(),
        kept: false,
        feature_override: carto_core::FeatureOverride {
            geometry: Some(GeometryOverride {
                crs: old.crs,
                base_hash: old.base_hash,
                path: old.source_path,
            }),
            ..Default::default()
        },
    };
    let lid: LayerId = id.parse().unwrap();
    session
        .project
        .layer_mut(lid)
        .unwrap()
        .feature_overrides
        .push_conflict(conflict.clone());
    session.project.refresh_schema_version();
    let package = dir.path().join("recycled.bcarto");
    session.save_package(&package).unwrap();
    let mut s = Session::open_package(&package).unwrap();
    let current = s.feature_geometry_get(&id, "0", None).unwrap();
    assert!(current.held.is_none() && current.held_reason.is_none());
    assert!(
        current
            .warnings
            .iter()
            .any(|w| w.contains("no longer identifies"))
    );
    s.feature_geometry_edit(
        &id,
        "0",
        None,
        FeatureGeometryEdit {
            document_id: current.document_id,
            revision: current.revision,
            base_hash: current.base_hash,
            path: Some(SourcePath::Polygon(vec![vec![
                [1., 0.],
                [3., 0.],
                [3., 3.],
                [1., 0.],
            ]])),
        },
    )
    .unwrap();
    assert_eq!(
        s.project
            .layer(lid)
            .unwrap()
            .feature_overrides
            .conflict(scope, "0"),
        Some(&conflict)
    );
}

#[test]
fn anchors_pick_and_move_the_drawn_road_without_changing_source() {
    if !spatial() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let road = dir.path().join("road.geojson");
    std::fs::write(&road,r#"{"type":"Feature","properties":{"code":"road"},"geometry":{"type":"LineString","coordinates":[[0,0],[2,0],[4,0]]}}"#).unwrap();
    let mut s = Session::new("Anchors");
    let layer = s.import_vector(&road, None).unwrap().id;
    s.project.layer_mut(layer.parse().unwrap()).unwrap().source = Some(keyed_source("code"));
    s.set_crs("EPSG:4326").unwrap();
    s.set_view_extent(carto_core::Bbox::new(-1., -1., 5., 5.))
        .unwrap();
    let surface = AnchorSurface::Map {
        width: 360,
        height: 360,
    };
    let pick = |s: &Session, p| {
        s.feature_anchor_inspect(AnchorQuery {
            surface: surface.clone(),
            selector: AnchorSelector::Hit {
                point: p,
                tolerance: 3.,
                layer_id: Some(layer.clone()),
            },
        })
        .unwrap()
    };
    let source = pick(&s, [180., 300.]).unwrap();
    let edit = |i: &AnchorInspection, point, snap_radius| AnchorEdit {
        drawing_token: None,
        surface: surface.clone(),
        layer_id: layer.clone(),
        key: i.geometry.key.clone(),
        document_id: i.geometry.document_id.clone(),
        revision: i.geometry.revision,
        base_hash: i.geometry.base_hash.clone(),
        action: AnchorAction::Move {
            vertex: 1,
            point,
            snap_radius,
        },
    };
    assert!(
        !s.feature_anchor_edit(edit(&source, [180., 300.], 4.))
            .unwrap()
            .changed
    );
    assert_eq!(s.revision(), source.geometry.revision);
    let move_up = edit(&source, [180., 180.], 0.);
    assert!(s.feature_anchor_edit(move_up.clone()).unwrap().changed);
    assert!(s.feature_anchor_edit(move_up).is_err(), "stale drag");
    assert!(
        pick(&s, [180., 300.]).is_none(),
        "the surveyed line is no longer drawn there"
    );
    let drawn = pick(&s, [180., 180.]).unwrap();
    assert_eq!(drawn.geometry.key, "road");
    assert_eq!(drawn.geometry.source_path, source.geometry.source_path);
    assert_eq!(drawn.geometry.base_hash, source.geometry.base_hash);
    assert!((200_000.0..240_000.0).contains(&drawn.deviation_m.unwrap()));
    assert!(
        s.feature_anchor_edit(edit(&drawn, [181., 299.], 4.))
            .unwrap()
            .changed
    );
    let back = pick(&s, [180., 300.]).unwrap();
    assert_eq!(
        back.geometry.representation.as_ref().unwrap().path,
        source.geometry.source_path,
        "snapping uses the exact source vertex"
    );
    s.undo().unwrap();
    let after_undo = pick(&s, [180., 180.]).unwrap();
    assert_eq!(after_undo.drawn_display, drawn.drawn_display);
    let pkg = dir.path().join("road.bcarto");
    s.save_package(&pkg).unwrap();
    let mut reopened = Session::open_package(&pkg).unwrap();
    assert_eq!(
        pick(&reopened, [180., 180.]).unwrap().drawn_display,
        drawn.drawn_display
    );
    reopened.set_layer_locked(&layer, true).unwrap();
    let locked = pick(&reopened, [180., 180.]).unwrap();
    assert!(locked.edit_blocked.is_some());
    assert!(
        reopened
            .feature_anchor_edit(edit(&locked, [160., 160.], 0.))
            .is_err()
    );
    assert_eq!(reopened.revision(), locked.geometry.revision);
}

/// A 10-point-per-degree view in these near-equatorial fixture coordinates.
fn add_anchor_frame(s: &mut Session, page: &str, at: [f64; 2], side: f64, rotation: f64) -> String {
    let spec = json!({
        "at_pt": at,
        "size_pt": [side, side],
        "center": [2., 2.],
        "scale_denominator": 11132. * 72. / 0.0254,
        "rotation_deg": rotation
    });
    s.add_frame(page, serde_json::from_value(spec).unwrap())
        .unwrap()
        .node
        .id
        .to_string()
}

#[test]
fn rotated_nested_frame_anchors_reset_only_the_frame_and_reject_a_locked_parent() {
    if !spatial() {
        return;
    }
    let (mut s, _dir, layer) = squares();
    s.set_crs("EPSG:4326").unwrap();
    let id = layer.parse().unwrap();
    s.project.layer_mut(id).unwrap().source = Some(keyed_source("code"));
    let base = s.feature_geometry_get(&layer, "A", None).unwrap();
    let mut shifted = base.source_path.clone();
    let carto_core::feature_override::SourcePath::Polygon(parts) = &mut shifted else {
        unreachable!()
    };
    for p in parts.iter_mut().flatten() {
        p[0] += 4.;
    }
    s.feature_geometry_edit(
        &layer,
        "A",
        None,
        FeatureGeometryEdit {
            document_id: base.document_id.clone(),
            revision: s.revision(),
            base_hash: base.base_hash.clone(),
            path: Some(shifted.clone()),
        },
    )
    .unwrap();
    let page = s
        .add_page(serde_json::from_value(json!({"size_pt":[240.,240.]})).unwrap())
        .unwrap()
        .id
        .to_string();
    let frame = add_anchor_frame(&mut s, &page, [20., 30.], 100., 90.);
    let group = s
        .art_group(std::slice::from_ref(&frame), None)
        .unwrap()
        .node
        .id
        .to_string();
    s.set_art(
        &group,
        serde_json::from_value(json!({"transform":[0.,-1.,1.,0.,10.,150.]})).unwrap(),
    )
    .unwrap();
    let surface = AnchorSurface::Frame {
        page_id: page,
        frame_id: frame.clone(),
    };
    let inspect = |s: &Session, selector| {
        s.feature_anchor_inspect(AnchorQuery {
            surface: surface.clone(),
            selector,
        })
        .unwrap()
    };
    let feature = || AnchorSelector::Feature {
        layer_id: layer.clone(),
        key: "A".into(),
    };
    let hit = |p| AnchorSelector::Hit {
        point: p,
        tolerance: 1.,
        layer_id: Some(layer.clone()),
    };
    let inherited = inspect(&s, feature()).unwrap();
    let carto_core::feature_override::SourcePath::Polygon(ref r) = inherited.source_display else {
        unreachable!()
    };
    assert!(
        (r[0][0][0] - 70.).abs() < 0.05 && (r[0][0][1] - 100.).abs() < 0.05,
        "{:?}",
        r[0][0]
    );
    assert!(!inspect(&s, hit([90., 80.])).is_some_and(|a| a.geometry.key == "A"));
    let reset = |i: &AnchorInspection| AnchorEdit {
        drawing_token: None,
        surface: surface.clone(),
        layer_id: layer.clone(),
        key: "A".into(),
        document_id: base.document_id.clone(),
        revision: i.geometry.revision,
        base_hash: base.base_hash.clone(),
        action: AnchorAction::Reset,
    };
    assert!(s.feature_anchor_edit(reset(&inherited)).unwrap().changed);
    let restored = inspect(&s, hit([90., 80.])).unwrap();
    assert_eq!(restored.geometry.key, "A");
    assert_eq!(restored.deviation_m, Some(0.));
    assert_eq!(
        s.feature_geometry_get(&layer, "A", None)
            .unwrap()
            .representation
            .unwrap()
            .path,
        shifted
    );
    s.undo().unwrap();
    assert_eq!(
        inspect(&s, feature()).unwrap().drawn_display,
        inherited.drawn_display
    );
    s.set_art_locked(&group, true).unwrap();
    let locked = inspect(&s, feature()).unwrap();
    assert!(locked.edit_blocked.is_some());
    assert!(s.feature_anchor_edit(reset(&locked)).is_err());
}

#[test]
fn anchor_key_refresh_and_write_require_drawn_ink_and_preserve_parked_edits() {
    if !spatial() {
        return;
    }
    let (mut s, _dir, layer) = squares();
    s.set_crs("EPSG:4326").unwrap();
    s.set_view_extent(carto_core::Bbox::new(-1., -1., 9., 9.))
        .unwrap();
    let surface = AnchorSurface::Map {
        width: 200,
        height: 200,
    };
    let current = |s: &Session| {
        s.feature_anchor_inspect(AnchorQuery {
            surface: surface.clone(),
            selector: AnchorSelector::Feature {
                layer_id: layer.clone(),
                key: "0".into(),
            },
        })
        .unwrap()
    };
    let selected = current(&s).unwrap();
    let edit = |rev, action| AnchorEdit {
        drawing_token: None,
        surface: surface.clone(),
        layer_id: layer.clone(),
        key: "0".into(),
        document_id: selected.geometry.document_id.clone(),
        revision: rev,
        base_hash: selected.geometry.base_hash.clone(),
        action,
    };
    s.set_layer_visibility(&layer, false).unwrap();
    assert!(current(&s).is_none());
    let rev = s.revision();
    assert!(
        s.feature_anchor_edit(edit(rev, AnchorAction::Reset))
            .is_err()
    );
    assert_eq!(s.revision(), rev);
    s.undo().unwrap();
    assert!(current(&s).is_some());
    s.set_view_extent(carto_core::Bbox::new(22., 22., 29., 29.))
        .unwrap();
    assert!(current(&s).is_none());
    s.undo().unwrap();
    let conflict = serde_json::from_value(json!({
        "scope":"layer", "key":"0", "reason":"geometry_changed", "kept":true,
        "from_release":"2025",
        "override":{"geometry":{
            "crs":selected.geometry.crs,
            "base_hash":"d".repeat(64),
            "path":selected.geometry.source_path
        }}
    }))
    .unwrap();
    s.project
        .layer_mut(layer.parse().unwrap())
        .unwrap()
        .feature_overrides
        .push_conflict(conflict);
    s.project.refresh_schema_version();
    let parked = current(&s).unwrap();
    assert!(parked.geometry.held.is_some());
    assert!(parked.edit_blocked.unwrap().contains("parked"));
    let bytes = s.project_json().unwrap();
    let rev = s.revision();
    for action in [
        AnchorAction::Move {
            vertex: 0,
            point: [35., 140.],
            snap_radius: 4.,
        },
        AnchorAction::Reset,
    ] {
        assert!(
            s.feature_anchor_edit(edit(rev, action))
                .unwrap_err()
                .to_string()
                .contains("parked")
        );
        assert_eq!(s.project_json().unwrap(), bytes);
    }
}

#[test]
fn anchor_snap_lands_the_drawn_handle_on_source_for_displaced_map_and_rotated_frame() {
    use carto_core::feature_override::SourcePath;
    if !spatial() {
        return;
    }
    let (mut s, _dir, layer) = squares();
    s.set_crs("EPSG:4326").unwrap();
    s.set_view_extent(carto_core::Bbox::new(-5., -5., 9., 9.))
        .unwrap();
    let page = s
        .add_page(serde_json::from_value(json!({"size_pt":[260.,260.]})).unwrap())
        .unwrap()
        .id
        .to_string();
    let frame = add_anchor_frame(&mut s, &page, [40., 50.], 150., 28.);
    let initial = s.feature_geometry_get(&layer, "0", None).unwrap();
    for surface in [
        AnchorSurface::Map {
            width: 280,
            height: 280,
        },
        AnchorSurface::Frame {
            page_id: page,
            frame_id: frame,
        },
    ] {
        let scope = surface.frame();
        s.feature_override_set(
            &layer,
            "0",
            scope,
            FeatureOverridePatch {
                offset_pt: Some([12., -9.]),
                ..FeatureOverridePatch::default()
            },
        )
        .unwrap();
        let get = |s: &Session| {
            s.feature_anchor_inspect(AnchorQuery {
                surface: surface.clone(),
                selector: AnchorSelector::Feature {
                    layer_id: layer.clone(),
                    key: "0".into(),
                },
            })
            .unwrap()
            .unwrap()
        };
        let selected = get(&s);
        let start = |p: &SourcePath| {
            let SourcePath::Polygon(r) = p else {
                unreachable!()
            };
            r[0][0]
        };
        let [x, y] = start(&selected.source_display);
        s.feature_anchor_edit(AnchorEdit {
            drawing_token: None,
            surface: surface.clone(),
            layer_id: layer.clone(),
            key: "0".into(),
            document_id: selected.geometry.document_id,
            revision: selected.geometry.revision,
            base_hash: initial.base_hash.clone(),
            action: AnchorAction::Move {
                vertex: 0,
                point: [x + 1., y + 1.],
                snap_radius: 3.,
            },
        })
        .unwrap();
        let final_state = get(&s);
        let [a, b] = start(&final_state.drawn_display);
        assert!((x - a).hypot(y - b) < 1e-6, "{x} {y} vs {a} {b}");
        assert_eq!(final_state.display_offset, selected.display_offset);
        assert_eq!(final_state.geometry.source_path, initial.source_path);
        s.undo().unwrap();
        assert_eq!(get(&s).drawn_display, selected.drawn_display);
    }
}

#[test]
fn anchor_frame_group_clip_limits_hits_handles_release_and_snap_candidates() {
    use carto_core::feature_override::SourcePath;
    if !spatial() {
        return;
    }
    let (mut s, _dir, layer) = squares();
    s.set_crs("EPSG:4326").unwrap();
    let page = s
        .add_page(serde_json::from_value(json!({"size_pt":[260.,260.]})).unwrap())
        .unwrap()
        .id
        .to_string();
    let frame = add_anchor_frame(&mut s, &page, [40., 50.], 150., 0.);
    let cover = s
        .add_rect(
            &page,
            serde_json::from_value(json!({"at_pt":[100.,100.],"size_pt":[120.,100.]})).unwrap(),
        )
        .unwrap()
        .node
        .id
        .to_string();
    let group = s
        .art_group(&[frame.clone(), cover.clone()], None)
        .unwrap()
        .node
        .id
        .to_string();
    s.art_clip_make(&group, Some(&cover)).unwrap();
    let surface = AnchorSurface::Frame {
        page_id: page,
        frame_id: frame,
    };
    let query = |s: &Session, selector| {
        s.feature_anchor_inspect(AnchorQuery {
            surface: surface.clone(),
            selector,
        })
        .unwrap()
    };
    let key = || AnchorSelector::Feature {
        layer_id: layer.clone(),
        key: "0".into(),
    };
    let selected = query(&s, key()).unwrap();
    assert_eq!(selected.ancestor_clips.len(), 1);
    assert!(
        query(
            &s,
            AnchorSelector::Hit {
                point: [99., 144.],
                tolerance: 4.,
                layer_id: None
            }
        )
        .is_none()
    );
    let edit = |vertex, point| AnchorEdit {
        drawing_token: None,
        surface: surface.clone(),
        layer_id: layer.clone(),
        key: "0".into(),
        document_id: selected.geometry.document_id.clone(),
        revision: selected.geometry.revision,
        base_hash: selected.geometry.base_hash.clone(),
        action: AnchorAction::Move {
            vertex,
            point,
            snap_radius: 12.,
        },
    };
    assert!(
        s.feature_anchor_edit(edit(0, [101., 144.])).is_err(),
        "the first handle starts behind the clip"
    );
    assert!(
        s.feature_anchor_edit(edit(1, [99., 144.])).is_err(),
        "the pointer released behind the clip"
    );
    assert_eq!(s.revision(), selected.geometry.revision);
    let target = [101., 144.];
    assert!(s.feature_anchor_edit(edit(1, target)).unwrap().changed);
    let SourcePath::Polygon(r) = query(&s, key()).unwrap().drawn_display else {
        unreachable!()
    };
    assert!(
        (r[0][1][0] - target[0]).hypot(r[0][1][1] - target[1]) < 1e-5,
        "the hidden first source vertex must not attract the snap: {:?}",
        r[0][1]
    );
}
