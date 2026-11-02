use super::*;
use crate::style_query::Slot;

const LIMIT: u64 = 32 << 20;

fn database(limit: u64) -> Database {
    // These tests exercise actual borrowed DuckDB rows and repair SQL; no
    // spatial extension or fetched fixture is needed for literal GeoJSON.
    let conn = Connection::open_in_memory().unwrap();
    let project_catalog = ProjectCatalog::capture(&conn).unwrap();
    let mut db = Database {
        conn,
        project_catalog,
        id: 0,
        parser: OnceCell::new(),
        export_rows: None,
        file_owner: None,
    };
    db.set_export_row_limit(TerrainReadControl::new(64 << 20).unwrap(), limit);
    db
}
fn query(sql: String) -> CompiledQuery {
    CompiledQuery {
        sql,
        params: Vec::new(),
        slots: Vec::new(),
        repair_sql: None,
        tables: Vec::new(),
    }
}
fn line(points: usize) -> String {
    let coordinates = (0..points)
        .map(|i| format!("[{i}.1234567890123,{i}.2345678901234]"))
        .collect::<Vec<_>>()
        .join(",");
    format!(r#"{{"type":"LineString","coordinates":[{coordinates}]}}"#)
}
fn used(db: &Database) -> (u64, u64) {
    let limit = db.export_rows.as_ref().unwrap();
    (limit.retained.get(), limit.scratch.get())
}

#[test]
fn strict_line_shapes_count_short_coordinates_and_empty_parts() {
    let control = TerrainReadControl::new(64 << 20).unwrap();
    let expected = geometry::Counts {
        points: 3,
        parts: 4,
        multi: true,
    };
    assert_eq!(
        geometry::count(
            br#"{"type":"MultiLineString","coordinates":[[],[[0,0]],[],[[1e-20,-2],[3,4]]]}"#,
            &control
        )
        .unwrap(),
        Some(expected)
    );
    let empty_parts = format!(
        r#"{{"type":"MultiLineString","coordinates":[{}]}}"#,
        vec!["[]"; 4096].join(",")
    );
    let counts = geometry::count(empty_parts.as_bytes(), &control)
        .unwrap()
        .unwrap();
    assert_eq!((counts.points, counts.parts), (0, 4096));
    assert!(counts.retained().unwrap() >= 4096 * size_of::<Vec<[f64; 2]>>() as u64);
    let short = format!(
        r#"{{"type":"LineString","coordinates":[{}]}}"#,
        vec!["[0,0]"; 4096].join(",")
    );
    let counts = geometry::count(short.as_bytes(), &control)
        .unwrap()
        .unwrap();
    assert_eq!((counts.points, counts.parts), (4096, 1));
    assert!(counts.workspace(short.len() as u64 * 64).unwrap() > short.len() as u64 * 64);
}

#[test]
fn unrecognized_shapes_keep_the_original_cumulative_geometry_allowance() {
    let db = database(LIMIT);
    let state = db.export_rows.as_ref().unwrap();
    let long = format!(
        r#"{{"type":"LineString","coordinates":[[0.{},0]]}}"#,
        "1".repeat(80)
    );
    for text in [
        r#"{"coordinates":[[0,0]],"type":"LineString"}"#,
        r#"{"type":"LineString","coordinates":[[0,0,1]]}"#,
        r#"{"type":"LineString","coordinates":[[0]]}"#,
        r#"{"type":"LineString","coordinates":[[0,0]],"bbox":[0,0,1,1]}"#,
        r#"{"type":"LineString","coordinates":[[0,0]],"coordinates":[]}"#,
        r#"{"type":"LineString","type":"LineString","coordinates":[]}"#,
        r#"{"type":"LineString","coordinates":[],"custom":{}}"#,
        r#"{"t\u0079pe":"LineString","coordinates":[]}"#,
        r#"{"type":"GeometryCollection","geometries":[]}"#,
        r#"{"type":"LineString","coordinates":[[1e999,0]]}"#,
        r#"{"type":"LineString","coordinates":[[null,0]]}"#,
        r#"{"type":"LineString","coordinates":[[0,0]]} false"#,
        r#"{"type":"LineString","coordinates":[[0,0]"#,
        &long,
    ] {
        assert_eq!(
            state.geometry(text.as_bytes(), 0).unwrap(),
            (text.len() as u64 * 64, 0),
            "{text}"
        );
        assert_eq!(
            used(&db),
            (0, 0),
            "counting cannot allocate a retained geometry"
        );
    }
}

#[test]
fn many_rows_keep_raw_strings_and_prior_rules_but_share_parser_high_water() {
    let db = database(LIMIT);
    let geometry = line(64);
    let count = 800usize;
    assert!(geometry.len() as u64 * count as u64 * 64 > LIMIT);
    let first = db
        .query_styled_export(&query(format!(
            "SELECT i::BIGINT, {} FROM range({}) t(i)",
            quote_literal(&geometry),
            count / 2
        )))
        .unwrap();
    let first_usage = used(&db);
    let second = db
        .query_styled_export(&query(format!(
            "SELECT i::BIGINT, {} FROM range({}, {count}) t(i)",
            quote_literal(&geometry),
            count / 2
        )))
        .unwrap();
    let final_usage = used(&db);
    assert_eq!(first.len() + second.len(), count);
    assert!(
        first
            .iter()
            .chain(&second)
            .enumerate()
            .all(|(i, row)| row.feature_id == i as i64
                && row.geojson == geometry
                && row.values.is_empty())
    );
    assert_eq!(
        first_usage.1, final_usage.1,
        "only one row's DOM/conversion workspace coexists"
    );
    assert!(
        final_usage.0 > first_usage.0 + geometry.len() as u64 * (count / 2) as u64,
        "the earlier rule and raw unread strings stay charged"
    );
    assert!(final_usage.0 + final_usage.1 <= LIMIT);
}

#[test]
fn cumulative_retained_lines_still_hit_the_unchanged_limit() {
    let db = database(LIMIT);
    let geometry = line(64);
    let error = db
        .query_styled_export(&query(format!(
            "SELECT i::BIGINT, {} FROM range(10000) t(i)",
            quote_literal(&geometry)
        )))
        .unwrap_err();
    assert!(
        error.to_string().contains("admitted row/IR budget"),
        "{error}"
    );
    let (retained, scratch) = used(&db);
    assert!(retained > LIMIT / 2 && retained + scratch <= LIMIT);
    // Partial-query failure does not erase previously charged/retained rules.
    assert!(
        db.query_styled_export(&query(format!(
            "SELECT i::BIGINT, {} FROM range(10000) t(i)",
            quote_literal(&geometry)
        )))
        .is_err()
    );
    assert!(used(&db).0 >= retained);
}

#[test]
fn repair_replacements_preserve_ids_values_and_admit_sql_before_allocation() {
    let db = database(LIMIT);
    let geometry = line(3);
    let mut compiled = query("SELECT id, NULL::VARCHAR, 'label' FROM (VALUES (CAST('-9223372036854775808' AS BIGINT)), (9223372036854775807::BIGINT)) t(id)".into());
    compiled.slots.push(Slot {
        layer: 0,
        property: Property::LabelText,
        sql: "'label'".into(),
    });
    compiled.repair_sql = Some(format!(
        "SELECT id, {} FROM (VALUES (CAST('-9223372036854775808' AS BIGINT)), (9223372036854775807::BIGINT)) t(id) WHERE id IN ",
        quote_literal(&geometry)
    ));
    let rows = db.query_styled_export(&compiled).unwrap();
    assert_eq!(
        rows.iter().map(|r| r.feature_id).collect::<Vec<_>>(),
        [i64::MIN, i64::MAX]
    );
    assert!(rows.iter().all(|r| r.geojson == geometry
        && r.repair == ClipRepair::Repaired
        && r.values == [Some(SlotValue::Text("label".into()))]));
    let after = used(&db);
    assert!(after.1 >= geometry.len() as u64 * 64);

    let small = database(1);
    let mut missing = vec![StyledRow {
        feature_id: i64::MIN,
        geojson: String::new(),
        values: Vec::new(),
        repair: ClipRepair::Skipped,
    }];
    let before = missing.clone();
    assert!(
        small
            .repair_clipped_export(&compiled, &mut missing)
            .unwrap_err()
            .to_string()
            .contains("admitted row/IR budget")
    );
    assert_eq!(missing, before);
    assert_eq!(used(&small), (0, 0));
}

#[test]
fn backing_storage_and_value_limits_refuse_before_copy() {
    let db = database(128);
    assert!(db.admit_representation_sql(1, 1).is_err());
    assert!(db.admit_representation_sql(usize::MAX, 1).is_err());
    assert_eq!(used(&db), (0, 0), "refused before allocating path SQL");
    let mut rows = Vec::<StyledRow>::new();
    assert!(db.reserve_export_row_storage(&mut rows, 4).is_err());
    assert_eq!(rows.capacity(), 0);
    assert_eq!(used(&db), (0, 0));
    assert!(
        db.reserve_export_row_storage(&mut rows, usize::MAX)
            .is_err()
    );
    assert_eq!(rows.capacity(), 0);

    let db = database(LIMIT);
    assert!(
        db.query_styled_export(&query("SELECT 1::BIGINT, repeat('x',1048577)".into()))
            .unwrap_err()
            .to_string()
            .contains("1048576 bytes")
    );
    let mut text = query("SELECT 1::BIGINT, NULL::VARCHAR, repeat('x',4097)".into());
    text.slots.push(Slot {
        layer: 0,
        property: Property::LabelText,
        sql: "repeat('x',4097)".into(),
    });
    assert!(
        db.query_styled_export(&text)
            .unwrap_err()
            .to_string()
            .contains("4096 bytes")
    );
    assert!(db.validate_export_symbol_count(33).is_err());
}

#[test]
fn cancellation_does_not_become_generic_fallback_or_publish_rows() {
    let db = database(LIMIT);
    let state = db.export_rows.as_ref().unwrap();
    state.control.cancel();
    assert!(
        state
            .geometry(line(128).as_bytes(), 0)
            .unwrap_err()
            .to_string()
            .to_lowercase()
            .contains("cancel")
    );
    assert_eq!(used(&db), (0, 0));
    assert!(
        db.query_styled_export(&query(format!(
            "SELECT i::BIGINT, {} FROM range(1000) t(i)",
            quote_literal(&line(64))
        )))
        .unwrap_err()
        .to_string()
        .to_lowercase()
        .contains("cancel")
    );
    assert_eq!(used(&db), (0, 0));
    assert!(
        geometry::Counts {
            points: u64::MAX,
            parts: 1,
            multi: false
        }
        .retained()
        .is_err()
    );
}

#[test]
fn internal_duckdb_geojson_order_is_recognized_without_replacing_the_parser() {
    let db = Database::open_in_memory().unwrap();
    let control = TerrainReadControl::new(64 << 20).unwrap();
    for (wkt, points, parts, multi) in [
        ("LINESTRING (0 0, 1.5 2.5, -3 4)", 3, 1, false),
        ("MULTILINESTRING ((0 0, 1 1), (2 3, 4 5))", 4, 2, true),
    ] {
        let encoded: String = db
            .conn
            .query_row(
                &format!(
                    "SELECT ST_AsGeoJSON(ST_GeomFromText({}))",
                    quote_literal(wkt)
                ),
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(
            geometry::count(encoded.as_bytes(), &control).unwrap(),
            Some(geometry::Counts {
                points,
                parts,
                multi
            }),
            "{encoded}"
        );
    }
}
