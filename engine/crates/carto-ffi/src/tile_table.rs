//! Read-only vector tile attributes through the FFI (#273). The scope and
//! selection results are the session's JSON (as `tile_layer_status` is);
//! a page is a record whose cells are aligned to its property columns, so
//! the app's table draws them as it draws an imported layer's.

use carto_session::{SessionError, TileScopeRequest, TileTableQuery};

use crate::table::{CellValue, TableQuery};
use crate::{Engine, EngineError, ViewExtent};

/// What a tile table snapshot browses: the tiles of the last canvas frame,
/// or one zoom (optionally inside a rectangle of the map, in the map CRS).
#[derive(Debug, Clone, PartialEq, uniffi::Enum)]
pub enum TileScopeSpec {
    View,
    Zoom { zoom: u8, bbox: Option<ViewExtent> },
}

/// One property key of a snapshot.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct TilePropertyColumn {
    pub key: String,
    /// DuckDB `json_type` names (`VARCHAR`, `BIGINT`, `UBIGINT`, `DOUBLE`,
    /// `BOOLEAN`, `NULL`): more than one is a mixed column.
    pub types: Vec<String>,
    /// Rows of the snapshot that have the key.
    pub present: u64,
}

/// One row of a snapshot.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct TileTableRow {
    /// The cache fid: what `resolve_tile_features` and
    /// `zoom_to_tile_features` take.
    pub feature_id: i64,
    pub z: u8,
    pub x: u32,
    pub y: u32,
    /// The MVT feature id as decimal text, when recorded.
    pub source_id: Option<String>,
    /// One per column of the page; a missing key is `Null`, an integer
    /// above `i64` is `Other` (its exact text), an object or list `Other`
    /// (its JSON).
    pub cells: Vec<CellValue>,
    /// The original properties as JSON text.
    pub properties_json: String,
}

/// One page of a snapshot.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct TileTablePage {
    pub snapshot_id: String,
    pub columns: Vec<TilePropertyColumn>,
    pub rows: Vec<TileTableRow>,
    /// Rows the filter keeps, over all pages.
    pub total: i64,
    /// Rows of the snapshot.
    pub scope_rows: i64,
    /// The snapshot's zoom.
    pub zoom: u8,
    /// Cached tiles in the snapshot: what `scope_rows` are rows of.
    pub snapshot_tiles: u64,
    /// Tiles of the range cached after the snapshot.
    pub newer_tiles: u32,
}

/// A JSON property value as a table cell.
fn cell(value: Option<&serde_json::Value>) -> CellValue {
    use serde_json::Value;
    match value {
        None | Some(Value::Null) => CellValue::Null,
        Some(Value::Bool(b)) => CellValue::Boolean(*b),
        Some(Value::String(s)) => CellValue::Text(s.clone()),
        Some(Value::Number(n)) => match (n.as_i64(), n.as_f64()) {
            (Some(i), _) => CellValue::Integer(i),
            (None, _) if n.is_u64() => CellValue::Other(n.to_string()),
            (None, Some(f)) => CellValue::Real(f),
            (None, None) => CellValue::Other(n.to_string()),
        },
        Some(other) => CellValue::Other(other.to_string()),
    }
}

impl From<carto_session::TileTablePage> for TileTablePage {
    fn from(p: carto_session::TileTablePage) -> Self {
        let rows = p
            .rows
            .into_iter()
            .map(|r| TileTableRow {
                feature_id: r.feature_id,
                z: r.key.z,
                x: r.key.x,
                y: r.key.y,
                source_id: r.source_id,
                cells: p
                    .columns
                    .iter()
                    .map(|c| cell(r.properties.get(&c.key)))
                    .collect(),
                properties_json: r.properties.to_string(),
            })
            .collect();
        TileTablePage {
            snapshot_id: p.snapshot_id,
            columns: p
                .columns
                .into_iter()
                .map(|c| TilePropertyColumn {
                    key: c.key,
                    types: c.types,
                    present: c.present,
                })
                .collect(),
            rows,
            total: p.total,
            scope_rows: p.scope_rows,
            zoom: p.zoom,
            snapshot_tiles: p.snapshot_tiles,
            newer_tiles: p.newer_tiles,
        }
    }
}

fn json_error(e: serde_json::Error) -> EngineError {
    EngineError::from(SessionError::from(e))
}

#[uniffi::export]
impl Engine {
    /// A snapshot of vector tile layer `layer_id`'s cached attributes, as
    /// the session's `TileTableScope` JSON: its opaque `snapshot_id`, the
    /// coverage (tiles in scope, cached, empty, pinned, missing), the rows
    /// in those cached tiles, the property columns, `read_only` and
    /// `materialize` (never available). Reads only; contacts no server.
    pub fn tile_table_scope(
        &self,
        layer_id: String,
        scope: TileScopeSpec,
    ) -> Result<String, EngineError> {
        let request = match scope {
            TileScopeSpec::View => TileScopeRequest::View,
            TileScopeSpec::Zoom { zoom, bbox } => TileScopeRequest::Zoom {
                zoom,
                bbox: bbox.map(|b| carto_session::Bbox::new(b.min_x, b.min_y, b.max_x, b.max_y)),
            },
        };
        let scope = self.with(|s| s.tile_table_scope(&layer_id, &request))?;
        serde_json::to_string(&scope).map_err(json_error)
    }

    /// One page of a snapshot, sorted by a property key (`query.sort`) and
    /// filtered with SQL on `fid`, `z`, `x`, `y`, `source_id` and
    /// `properties`. A stale snapshot (a tile evicted or fetched again) is
    /// an error that says so; no other rows are returned.
    pub fn query_tile_table(
        &self,
        layer_id: String,
        snapshot_id: String,
        query: TableQuery,
    ) -> Result<TileTablePage, EngineError> {
        let query = TileTableQuery {
            snapshot_id,
            offset: query.offset,
            limit: query.limit,
            sort: query.sort.map(|s| carto_session::SortSpec {
                column: s.column,
                descending: s.descending,
            }),
            filter: query.filter,
        };
        self.with(|s| s.query_tile_table(&layer_id, &query).map(Into::into))
    }

    /// Check a tile table filter without running it: `None` when DuckDB
    /// accepts it on the snapshot's rows, else its one-line objection.
    pub fn check_tile_table_filter(
        &self,
        layer_id: String,
        snapshot_id: String,
        filter: String,
    ) -> Result<Option<String>, EngineError> {
        self.with(|s| s.check_tile_table_filter(&layer_id, &snapshot_id, &filter))
    }

    /// The session's `TileSelectionResolution` JSON for these fids: each
    /// current or stale (with the reason), and the current ones' extent.
    pub fn resolve_tile_features(
        &self,
        layer_id: String,
        snapshot_id: String,
        feature_ids: Vec<i64>,
    ) -> Result<String, EngineError> {
        let r = self.with(|s| s.resolve_tile_features(&layer_id, &snapshot_id, &feature_ids))?;
        serde_json::to_string(&r).map_err(json_error)
    }

    /// Frame the snapshot's current features among these fids, padded 5 %,
    /// as one undo step; `zoomed` false (the view unchanged) when none is.
    pub fn zoom_to_tile_features(
        &self,
        layer_id: String,
        snapshot_id: String,
        feature_ids: Vec<i64>,
    ) -> Result<String, EngineError> {
        let r = self.with(|s| s.zoom_to_tile_features(&layer_id, &snapshot_id, &feature_ids))?;
        serde_json::to_string(&r).map_err(json_error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{TileUrlSpec, VectorTileSpec};
    use carto_data::tiles::{TileBudget, TileCoord, XyzFetcher, test_tiles};
    use carto_testkit::catalog::server::{Fault, FaultServer, Resource};
    use serde_json::json;

    #[test]
    fn cells_follow_json_types() {
        assert_eq!(cell(None), CellValue::Null);
        assert_eq!(cell(Some(&json!(null))), CellValue::Null);
        assert_eq!(cell(Some(&json!(-3))), CellValue::Integer(-3));
        assert_eq!(
            cell(Some(&json!(18446744073709551615u64))),
            CellValue::Other("18446744073709551615".into())
        );
        assert_eq!(cell(Some(&json!(2.5))), CellValue::Real(2.5));
        assert_eq!(cell(Some(&json!("a"))), CellValue::Text("a".into()));
        assert_eq!(cell(Some(&json!(true))), CellValue::Boolean(true));
    }

    /// The FFI returns the session's JSON for scope and selection, a page
    /// with cells aligned to its columns, and the session's errors; one
    /// zoom is one undo step. The tile is served by a loopback server and
    /// cached through the cache's own fetch path.
    #[test]
    fn tile_table_ffi_round_trips_engine_json() {
        let server = FaultServer::start();
        let mvt = test_tiles::mvt_with(&[(
            "water",
            &[
                (
                    Some(7),
                    "POLYGON ((0 0,4096 0,4096 4096,0 4096,0 0))",
                    json!({"class": "ocean", "depth": 18446744073709551615u64}),
                ),
                (None, "POINT (10 10)", json!({"name": "buoy"})),
            ],
        )]);
        server.script(
            "/0/0/0.pbf",
            vec![Fault::Ok(Resource::new(
                mvt,
                "\"t1\"",
                "application/x-protobuf",
            ))],
        );
        let engine = Engine::new();
        let template = server.url("/{z}/{x}/{y}.pbf");
        let Ok(layer) = engine.add_vector_tile_layer(VectorTileSpec {
            name: "Water".into(),
            url: TileUrlSpec::Xyz {
                url: template.clone(),
            },
            source_layer: "water".into(),
            min_zoom: 0,
            max_zoom: 14,
            attribution: None,
        }) else {
            eprintln!("skipped tile_table_ffi_round_trips_engine_json: no spatial");
            return;
        };
        let layer = layer.id;
        let table = carto_session::TileUrl::Xyz(template.clone()).table_name();
        engine
            .with(|s| {
                let keep = Vec::new;
                s.database()
                    .unwrap()
                    .fetch_tile_within(
                        &table,
                        TileCoord::new(0, 0, 0).unwrap(),
                        &XyzFetcher::new(&template).unwrap(),
                        &TileBudget {
                            max_rows: 100,
                            keep: &keep,
                        },
                    )
                    .unwrap();
                Ok(())
            })
            .unwrap();
        let request = TileScopeRequest::Zoom {
            zoom: 0,
            bbox: None,
        };
        let text = engine
            .tile_table_scope(
                layer.clone(),
                TileScopeSpec::Zoom {
                    zoom: 0,
                    bbox: None,
                },
            )
            .unwrap();
        let direct = engine
            .with(|s| Ok(serde_json::to_string(&s.tile_table_scope(&layer, &request)?).unwrap()))
            .unwrap();
        assert_eq!(text, direct);
        let scope: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(scope["read_only"], true);
        assert_eq!(scope["materialize"]["available"], false);
        let snapshot = scope["snapshot_id"].as_str().unwrap().to_string();
        let page = engine
            .query_tile_table(
                layer.clone(),
                snapshot.clone(),
                TableQuery {
                    offset: 0,
                    limit: 10,
                    sort: None,
                    filter: None,
                },
            )
            .unwrap();
        let keys: Vec<&str> = page.columns.iter().map(|c| c.key.as_str()).collect();
        assert_eq!(keys, ["class", "depth", "name"]);
        assert_eq!(page.rows.len(), 2);
        let ocean = page.rows.iter().find(|r| r.source_id.is_some()).unwrap();
        assert_eq!(ocean.source_id.as_deref(), Some("7"));
        assert_eq!(
            ocean.cells,
            [
                CellValue::Text("ocean".into()),
                CellValue::Other("18446744073709551615".into()),
                CellValue::Null
            ]
        );
        assert_eq!((page.total, page.scope_rows, page.newer_tiles), (2, 2, 0));
        assert!(
            engine
                .check_tile_table_filter(
                    layer.clone(),
                    snapshot.clone(),
                    "true); DROP TABLE x; SELECT (1".into()
                )
                .unwrap()
                .is_some()
        );
        let resolved: serde_json::Value = serde_json::from_str(
            &engine
                .resolve_tile_features(layer.clone(), snapshot.clone(), vec![ocean.feature_id, 1])
                .unwrap(),
        )
        .unwrap();
        assert_eq!(resolved["current"], json!([ocean.feature_id]));
        assert_eq!(resolved["stale"], json!([1]));
        // The app passes every selected row: more than one agent call takes.
        let mut many: Vec<i64> = (1..=1500).collect();
        many.push(ocean.feature_id);
        let resolved: serde_json::Value = serde_json::from_str(
            &engine
                .resolve_tile_features(layer.clone(), snapshot.clone(), many)
                .unwrap(),
        )
        .unwrap();
        assert_eq!(resolved["current"], json!([ocean.feature_id]));
        assert_eq!(resolved["stale"].as_array().unwrap().len(), 1500);
        let zoomed: serde_json::Value = serde_json::from_str(
            &engine
                .zoom_to_tile_features(layer.clone(), snapshot.clone(), vec![ocean.feature_id])
                .unwrap(),
        )
        .unwrap();
        assert_eq!(zoomed["zoomed"], true);
        assert!(
            engine
                .query_tile_table(
                    layer,
                    "tts1:bad".into(),
                    TableQuery {
                        offset: 0,
                        limit: 10,
                        sort: None,
                        filter: None
                    }
                )
                .is_err()
        );
        assert_eq!(server.requests().len(), 1, "the one fetch");
    }
}
