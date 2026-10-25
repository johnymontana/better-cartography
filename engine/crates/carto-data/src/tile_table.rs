//! Read-only attribute reads of a vector tile cache table (#273): the rows
//! of one source layer in one zoom's tile range, as cached at one moment.
//!
//! A cache table is shared by every layer of a tile set and holds several
//! source layers and zooms, so every read here is scoped to one
//! [`TileScope`]: the source layer, one zoom, one rectangle of tiles and
//! the tiles fetched at or before `as_of_us`. Rows of another source
//! layer, zoom or table, and tiles stored after the snapshot, are never
//! read.
//!
//! Nothing here writes, takes `TILE_WRITES`, runs DDL or calls
//! [`Database::tile_table`]: an older package (no `source_id`, `pinned` or
//! `source_ids` column) is read as it is, and a table not made yet reads as
//! empty, as `tile_cache_totals` does.
//!
//! The user's filter is pasted into the scoped query, so it is guarded
//! twice with DuckDB's parser ([`one_select`]): alone, as `SELECT 1 FROM
//! __carto_tile_scope WHERE (<filter>)`, where the only table it may read
//! is the scope itself (so a subquery cannot read the cache table, which
//! would reveal another source layer, zoom or tile), and composed, where
//! the page and count statements must each be one `SELECT` (the #202
//! refusal of a smuggled statement). It sees `fid`, `z`, `x`, `y`,
//! `source_id` and `properties`, and is written as style SQL is:
//! `properties->>'class' = 'ocean'`.

use carto_core::Bbox;

use crate::db::{NO_PARAMETERS, failure, one_select, table_functions, transform_expr};
use crate::tiles::{MERCATOR_WIDTH, TileCoord, check_table_name};
use crate::{DataError, Database, SortSpec, quote_ident, quote_literal};

/// The name the scoped rows have in a filter's statement.
pub const TILE_SCOPE_ALIAS: &str = "__carto_tile_scope";

/// The table functions a tile filter may call: those that generate rows
/// from their arguments, none of the catalog's.
const TILE_FILTER_TABLE_FUNCTIONS: &[&str] = &["range", "generate_series", "unnest"];

/// The most property keys [`Database::tile_property_columns`] reports.
pub const TILE_PROPERTY_KEYS_MAX: usize = 200;

/// The most rows in one page of [`Database::query_tile_rows`].
pub const TILE_PAGE_ROWS_MAX: u32 = 1000;

/// Ids [`Database::tile_features_lookup`] binds per statement.
const IDS_PER_QUERY: usize = 1000;

/// A rectangle of tiles at one zoom, both ends inclusive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TileRange {
    pub z: u8,
    pub x0: u32,
    pub x1: u32,
    pub y0: u32,
    pub y1: u32,
}

impl TileRange {
    /// Every tile of zoom `z`.
    pub fn world(z: u8) -> Self {
        let last = (1u32 << z.min(30)) - 1;
        TileRange {
            z,
            x0: 0,
            x1: last,
            y0: 0,
            y1: last,
        }
    }

    /// The smallest range holding `tiles`, all at one zoom; `None` when
    /// there are none or they are at several zooms.
    pub fn of(tiles: &[TileCoord]) -> Option<Self> {
        let first = tiles.first()?;
        if tiles.iter().any(|t| t.z != first.z) {
            return None;
        }
        Some(TileRange {
            z: first.z,
            x0: tiles.iter().map(|t| t.x).min()?,
            x1: tiles.iter().map(|t| t.x).max()?,
            y0: tiles.iter().map(|t| t.y).min()?,
            y1: tiles.iter().map(|t| t.y).max()?,
        })
    }

    /// How many tiles it has.
    pub fn tiles(&self) -> u64 {
        (u64::from(self.x1) - u64::from(self.x0) + 1)
            * (u64::from(self.y1) - u64::from(self.y0) + 1)
    }

    pub fn contains(&self, tile: TileCoord) -> bool {
        tile.z == self.z
            && (self.x0..=self.x1).contains(&tile.x)
            && (self.y0..=self.y1).contains(&tile.y)
    }

    /// The range is a valid rectangle of zoom `z`'s tiles.
    pub fn is_valid(&self) -> bool {
        let n = 1u64 << self.z.min(30);
        self.z <= 30
            && self.x0 <= self.x1
            && self.y0 <= self.y1
            && u64::from(self.x1) < n
            && u64::from(self.y1) < n
    }

    /// `z = … AND x BETWEEN … AND y BETWEEN …` (integers only).
    fn sql(&self, prefix: &str) -> String {
        format!(
            "{prefix}z = {} AND {prefix}x BETWEEN {} AND {} AND {prefix}y BETWEEN {} AND {}",
            self.z, self.x0, self.x1, self.y0, self.y1
        )
    }
}

/// The tiles of `window` (EPSG:3857 metres) at exactly zoom `zoom`, as the
/// rectangle [`tiles_for_window`](crate::tiles::tiles_for_window) computes,
/// without its 64-tile cap or its fallback to a lower zoom: a browse is at
/// the zoom asked for. `None` for a window outside the world.
pub fn tile_range_for_window(window: Bbox, zoom: u8) -> Option<TileRange> {
    let half = MERCATOR_WIDTH / 2.0;
    let left = window.min_x.max(-half);
    let right = window.max_x.min(half);
    let bottom = window.min_y.max(-half);
    let top = window.max_y.min(half);
    if !(left < right && bottom < top) {
        return None;
    }
    let z = zoom.min(30);
    let n = 1u32 << z;
    let index = |v: f64| -> u32 { v.floor().clamp(0.0, f64::from(n - 1)) as u32 };
    Some(TileRange {
        z,
        x0: index((left + half) / MERCATOR_WIDTH * f64::from(n)),
        x1: index(((right + half) / MERCATOR_WIDTH * f64::from(n)).ceil() - 1.0),
        y0: index((half - top) / MERCATOR_WIDTH * f64::from(n)),
        y1: index(((half - bottom) / MERCATOR_WIDTH * f64::from(n)).ceil() - 1.0),
    })
}

/// What a browse reads: one zoom's tile range, as cached at `as_of_us` (the
/// tiles whose `fetched_at`, in epoch microseconds, is at most it).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TileScope {
    pub range: TileRange,
    pub as_of_us: i64,
}

/// One cached tile of a range, from [`Database::tile_scope_tiles`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScopeTile {
    pub coord: TileCoord,
    /// 200, or 404 for the negative cache (the source has no such tile).
    pub status: i16,
    pub fetched_at_us: i64,
    pub pinned: bool,
    /// It was stored with its features' source ids (#273); a tile cached
    /// before has none recorded.
    pub source_ids: bool,
}

/// One property key of the scoped rows, from
/// [`Database::tile_property_columns`].
#[derive(
    Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
pub struct TilePropertyColumn {
    pub key: String,
    /// The JSON types its values have, as DuckDB's `json_type` names them
    /// (`VARCHAR`, `BIGINT`, `UBIGINT`, `DOUBLE`, `BOOLEAN`, `NULL`, …),
    /// sorted: more than one is a mixed column.
    pub types: Vec<String>,
    /// How many of the scoped rows have the key (with any value, `null`
    /// included); the others are missing it.
    pub present: u64,
}

/// Which page of scoped rows [`Database::query_tile_rows`] reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TileRowQuery {
    pub offset: u64,
    /// 1 to [`TILE_PAGE_ROWS_MAX`].
    pub limit: u32,
    /// A discovered property key; `(z, x, y, fid)` order when `None`.
    pub sort: Option<SortSpec>,
    /// A SQL condition on `fid`, `z`, `x`, `y`, `source_id` and
    /// `properties`; blank or `None` keeps every row.
    pub filter: Option<String>,
}

/// One scoped row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TileRow {
    /// The cache's feature id (`tiles::feature_id`).
    pub fid: i64,
    pub coord: TileCoord,
    /// The MVT feature's id, when the source gave one and it was recorded.
    pub source_id: Option<u64>,
    /// The original properties, as JSON text.
    pub properties: String,
}

/// Where a feature of a cache table is, from
/// [`Database::tile_features_lookup`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FeatureTile {
    pub fid: i64,
    pub coord: TileCoord,
    /// When its tile was stored, in epoch microseconds.
    pub fetched_at_us: i64,
}

/// ` WHERE (<filter>\n)` for a filter that holds anything, else nothing. The
/// line break ends a `--` comment in the filter before the parenthesis.
fn where_clause(filter: Option<&str>) -> String {
    match filter.map(str::trim).filter(|f| !f.is_empty()) {
        Some(f) => format!(" WHERE ({f}\n)"),
        None => String::new(),
    }
}

/// A JSON path that names `key` as one member, whatever it holds (dots,
/// quotes, `$`, brackets), as a SQL literal.
fn key_path(key: &str) -> String {
    let escaped = key.replace('\\', "\\\\").replace('"', "\\\"");
    quote_literal(&format!("$.\"{escaped}\""))
}

/// Prepare `sql`, which [`one_select`] has passed with no parameters, and
/// check DuckDB found none either.
fn prepare_read<'c>(
    conn: &'c duckdb::Connection,
    sql: &str,
) -> duckdb::Result<duckdb::Statement<'c>> {
    let stmt = conn.prepare(sql)?;
    if stmt.parameter_count() != 0 {
        return Err(failure(NO_PARAMETERS));
    }
    Ok(stmt)
}

impl Database {
    /// The cached tiles of `range` in cache table `name`, sorted by
    /// `(z, x, y)`, those fetched after `as_of_us` left out when it is
    /// given. A table not made yet has none; a `_fetched` table from
    /// before `pinned` or `source_ids` reads them as `false`.
    pub fn tile_scope_tiles(
        &self,
        name: &str,
        range: TileRange,
        as_of_us: Option<i64>,
    ) -> Result<Vec<ScopeTile>, DataError> {
        check_table_name(name)?;
        let schema = self.tile_schema_state(name)?;
        if !schema.fetched {
            return Ok(Vec::new());
        }
        let fetched = quote_ident(&format!("{name}_fetched"));
        let pinned = if schema.pinned {
            "coalesce(pinned, false)"
        } else {
            "false"
        };
        let source_ids = if schema.source_ids {
            "coalesce(source_ids, false)"
        } else {
            "false"
        };
        let as_of = as_of_us
            .map(|t| format!(" AND epoch_us(fetched_at) <= {t}"))
            .unwrap_or_default();
        let sql = format!(
            "SELECT z, x, y, status, epoch_us(fetched_at), {pinned}, {source_ids} FROM {fetched} \
             WHERE {}{as_of} ORDER BY z, x, y",
            range.sql("")
        );
        self.run(|conn| {
            conn.prepare(&sql)?
                .query_map([], |row| {
                    Ok(ScopeTile {
                        coord: TileCoord {
                            z: row.get(0)?,
                            x: row.get(1)?,
                            y: row.get(2)?,
                        },
                        status: row.get(3)?,
                        fetched_at_us: row.get::<_, Option<i64>>(4)?.unwrap_or(0),
                        pinned: row.get(5)?,
                        source_ids: row.get(6)?,
                    })
                })?
                .collect()
        })
    }

    /// The zooms cache table `name` has tiles of, ascending, each with its
    /// number of cached tiles (empty ones included).
    pub fn cached_zooms(&self, name: &str) -> Result<Vec<(u8, u64)>, DataError> {
        check_table_name(name)?;
        if !self.tile_schema_state(name)?.fetched {
            return Ok(Vec::new());
        }
        let fetched = quote_ident(&format!("{name}_fetched"));
        self.run(|conn| {
            conn.prepare(&format!(
                "SELECT z, count(*)::UBIGINT FROM {fetched} GROUP BY z ORDER BY z"
            ))?
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect()
        })
    }

    /// `WITH __carto_tile_scope AS MATERIALIZED (…)`: the rows of
    /// `source_layer` in `scope`; `None` when the cache table or its
    /// `_fetched` table does not exist (nothing is cached).
    fn tile_scope_cte(
        &self,
        name: &str,
        source_layer: &str,
        scope: &TileScope,
    ) -> Result<Option<String>, DataError> {
        check_table_name(name)?;
        let schema = self.tile_schema_state(name)?;
        if !(schema.table && schema.fetched) {
            return Ok(None);
        }
        let t = quote_ident(name);
        let fetched = quote_ident(&format!("{name}_fetched"));
        let source_id = if schema.source_id {
            "source_id"
        } else {
            "NULL::UBIGINT AS source_id"
        };
        Ok(Some(format!(
            "WITH {TILE_SCOPE_ALIAS} AS MATERIALIZED (SELECT fid, z, x, y, {source_id}, properties \
             FROM {t} WHERE source_layer = {} AND {} AND (z, x, y) IN (SELECT z, x, y FROM \
             {fetched} WHERE {} AND epoch_us(fetched_at) <= {})) ",
            quote_literal(source_layer),
            scope.range.sql(""),
            scope.range.sql(""),
            scope.as_of_us
        )))
    }

    /// The property keys of `source_layer`'s rows in `scope`, sorted, with
    /// their JSON types and how many rows have each; at most
    /// [`TILE_PROPERTY_KEYS_MAX`], `.1` saying there were more.
    pub fn tile_property_columns(
        &self,
        name: &str,
        source_layer: &str,
        scope: &TileScope,
    ) -> Result<(Vec<TilePropertyColumn>, bool), DataError> {
        let Some(cte) = self.tile_scope_cte(name, source_layer, scope)? else {
            return Ok((Vec::new(), false));
        };
        let sql = format!(
            "{cte}SELECT j.key, list_sort(list_distinct(list(j.type))), count(*)::UBIGINT \
             FROM {TILE_SCOPE_ALIAS} s, json_each(s.properties) j GROUP BY j.key ORDER BY j.key \
             LIMIT {}",
            TILE_PROPERTY_KEYS_MAX + 1
        );
        let mut columns: Vec<TilePropertyColumn> = self.run(|conn| {
            conn.prepare(&sql)?
                .query_map([], |row| {
                    Ok(TilePropertyColumn {
                        key: row.get(0)?,
                        types: list_strings(row.get::<_, duckdb::types::Value>(1)?),
                        present: row.get(2)?,
                    })
                })?
                .collect()
        })?;
        let truncated = columns.len() > TILE_PROPERTY_KEYS_MAX;
        columns.truncate(TILE_PROPERTY_KEYS_MAX);
        Ok((columns, truncated))
    }

    /// How many rows of `source_layer` `scope` holds, and how many distinct
    /// source ids they have.
    pub fn tile_scope_counts(
        &self,
        name: &str,
        source_layer: &str,
        scope: &TileScope,
    ) -> Result<(i64, i64), DataError> {
        let Some(cte) = self.tile_scope_cte(name, source_layer, scope)? else {
            return Ok((0, 0));
        };
        self.run(|conn| {
            conn.query_row(
                &format!("{cte}SELECT count(*), count(DISTINCT source_id) FROM {TILE_SCOPE_ALIAS}"),
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
        })
    }

    /// The page and count statements of `query` over `scope`, each guarded
    /// as the [module docs](self) say. `None` (after guarding the filter
    /// alone) when nothing is cached.
    fn tile_row_statements(
        &self,
        name: &str,
        source_layer: &str,
        scope: &TileScope,
        query: &TileRowQuery,
        sort_keys: &[TilePropertyColumn],
    ) -> Result<Option<(String, String)>, DataError> {
        let filter = where_clause(query.filter.as_deref());
        let parser = self.parser()?;
        // (a) The filter alone may read the scoped rows and nothing else:
        // no other table, and none of the catalog functions `one_select`
        // allows elsewhere (`duckdb_tables()` would tell the shared cache
        // table's size and columns, which other source layers make up).
        let alone = format!("SELECT 1 FROM {TILE_SCOPE_ALIAS}{filter}");
        one_select(parser, &alone, 0, &[TILE_SCOPE_ALIAS])?;
        if let Some(name) = table_functions(parser, &alone)?.into_iter().find(|f| {
            !TILE_FILTER_TABLE_FUNCTIONS
                .iter()
                .any(|a| a.eq_ignore_ascii_case(f))
        }) {
            return Err(DataError::Db(failure(format!(
                "SQL can only read the layer's own tables: it reads the table function {name}()"
            ))));
        }
        let order = match &query.sort {
            None => "z, x, y, fid".to_string(),
            Some(sort) => {
                if !sort_keys.iter().any(|c| c.key == sort.column) {
                    return Err(DataError::Other(format!(
                        "no property “{}” in these cached tiles to sort by",
                        sort.column
                    )));
                }
                let dir = if sort.descending { "DESC" } else { "ASC" };
                let path = key_path(&sort.column);
                let v = format!("json_extract(properties, {path})");
                format!(
                    "CASE json_type({v}) WHEN 'BIGINT' THEN 0 WHEN 'UBIGINT' THEN 0 \
                     WHEN 'DOUBLE' THEN 0 WHEN 'VARCHAR' THEN 1 WHEN 'BOOLEAN' THEN 2 ELSE 3 END, \
                     CASE WHEN json_type({v}) IN ('BIGINT', 'UBIGINT', 'DOUBLE') \
                     THEN TRY_CAST({v} AS DOUBLE) END {dir} NULLS LAST, \
                     CASE WHEN json_type({v}) = 'VARCHAR' THEN json_extract_string(properties, {path}) \
                     END {dir} NULLS LAST, \
                     CASE WHEN json_type({v}) = 'BOOLEAN' THEN TRY_CAST({v} AS BOOLEAN) END {dir} \
                     NULLS LAST, z, x, y, fid"
                )
            }
        };
        let Some(cte) = self.tile_scope_cte(name, source_layer, scope)? else {
            return Ok(None);
        };
        let page = format!(
            "{cte}SELECT fid, z, x, y, source_id, CAST(properties AS VARCHAR) \
             FROM {TILE_SCOPE_ALIAS}{filter} ORDER BY {order} LIMIT {} OFFSET {}",
            query.limit, query.offset
        );
        let count = format!("{cte}SELECT count(*) FROM {TILE_SCOPE_ALIAS}{filter}");
        // (b) Each composed statement is one SELECT reading the cache only.
        let fetched = format!("{name}_fetched");
        one_select(parser, &page, 0, &[name, &fetched])?;
        one_select(parser, &count, 0, &[name, &fetched])?;
        Ok(Some((page, count)))
    }

    /// One page of `source_layer`'s rows in `scope` and how many the filter
    /// keeps. Sorted by a property key of `sort_keys` (numbers numerically,
    /// then strings, then booleans, a missing or `null` value last; a
    /// descending sort reverses the values within each type), ties and the
    /// default in `(z, x, y, fid)` order, so pages never overlap. A filter
    /// DuckDB cannot parse or bind, or that reads anything but the scoped
    /// rows, is refused as a [`DataError::Db`] before any row is read.
    pub fn query_tile_rows(
        &self,
        name: &str,
        source_layer: &str,
        scope: &TileScope,
        query: &TileRowQuery,
        sort_keys: &[TilePropertyColumn],
    ) -> Result<(Vec<TileRow>, i64), DataError> {
        if !(1..=TILE_PAGE_ROWS_MAX).contains(&query.limit) {
            return Err(DataError::Other(format!(
                "a page holds 1 to {TILE_PAGE_ROWS_MAX} rows, not {}",
                query.limit
            )));
        }
        let Some((page, count)) =
            self.tile_row_statements(name, source_layer, scope, query, sort_keys)?
        else {
            return Ok((Vec::new(), 0));
        };
        let rows = self.run(|conn| {
            prepare_read(conn, &page)?
                .query_map([], |row| {
                    Ok(TileRow {
                        fid: row.get(0)?,
                        coord: TileCoord {
                            z: row.get(1)?,
                            x: row.get(2)?,
                            y: row.get(3)?,
                        },
                        source_id: row.get(4)?,
                        properties: row.get::<_, Option<String>>(5)?.unwrap_or_default(),
                    })
                })?
                .collect::<duckdb::Result<Vec<_>>>()
        })?;
        let total = self.run(|conn| prepare_read(conn, &count)?.query_row([], |r| r.get(0)))?;
        Ok((rows, total))
    }

    /// Check a filter for [`query_tile_rows`](Self::query_tile_rows)
    /// without running it: both guards, then preparing the count statement
    /// binds its columns. A refusal is the [`DataError::Db`] the query
    /// would meet.
    pub fn check_tile_filter(
        &self,
        name: &str,
        source_layer: &str,
        scope: &TileScope,
        filter: &str,
    ) -> Result<(), DataError> {
        let query = TileRowQuery {
            offset: 0,
            limit: 1,
            sort: None,
            filter: Some(filter.to_string()),
        };
        let Some((_, count)) = self.tile_row_statements(name, source_layer, scope, &query, &[])?
        else {
            return Ok(());
        };
        self.run(|conn| prepare_read(conn, &count).map(drop))
    }

    /// Where the features of `source_layer` with these fids are in cache
    /// table `name`, with when their tiles were stored, read in one
    /// statement per thousand ids (each one consistent snapshot). A fid
    /// not cached is left out.
    pub fn tile_features_lookup(
        &self,
        name: &str,
        source_layer: &str,
        fids: &[i64],
    ) -> Result<Vec<FeatureTile>, DataError> {
        check_table_name(name)?;
        let schema = self.tile_schema_state(name)?;
        if !(schema.table && schema.fetched) || fids.is_empty() {
            return Ok(Vec::new());
        }
        let t = quote_ident(name);
        let fetched = quote_ident(&format!("{name}_fetched"));
        let mut out = Vec::new();
        for ids in fids.chunks(IDS_PER_QUERY) {
            let placeholders = vec!["?"; ids.len()].join(", ");
            let sql = format!(
                "SELECT t.fid, t.z, t.x, t.y, epoch_us(f.fetched_at) FROM {t} t JOIN {fetched} f \
                 ON f.z = t.z AND f.x = t.x AND f.y = t.y \
                 WHERE t.source_layer = ? AND t.fid IN ({placeholders}) ORDER BY t.fid, t.z, t.x, t.y"
            );
            let mut params: Vec<&dyn duckdb::ToSql> = vec![&source_layer];
            params.extend(ids.iter().map(|id| id as &dyn duckdb::ToSql));
            let found: Vec<FeatureTile> = self.run(|conn| {
                conn.prepare(&sql)?
                    .query_map(params.as_slice(), |row| {
                        Ok(FeatureTile {
                            fid: row.get(0)?,
                            coord: TileCoord {
                                z: row.get(1)?,
                                x: row.get(2)?,
                                y: row.get(3)?,
                            },
                            fetched_at_us: row.get::<_, Option<i64>>(4)?.unwrap_or(0),
                        })
                    })?
                    .collect()
            })?;
            out.extend(found);
        }
        Ok(out)
    }

    /// The extent in `target_crs` of the features of `source_layer` with
    /// these fids that are in `scope`, the geometry reprojected from
    /// EPSG:3857 as [`features_extent`](Self::features_extent) reprojects a
    /// table's; `None` when none of them is in it or has a geometry on the
    /// map.
    pub fn tile_features_extent(
        &self,
        name: &str,
        source_layer: &str,
        scope: &TileScope,
        fids: &[i64],
        target_crs: &str,
    ) -> Result<Option<Bbox>, DataError> {
        check_table_name(name)?;
        let schema = self.tile_schema_state(name)?;
        if !(schema.table && schema.fetched) || fids.is_empty() {
            return Ok(None);
        }
        let t = quote_ident(name);
        let fetched = quote_ident(&format!("{name}_fetched"));
        let expr = transform_expr("geom", "EPSG:3857", target_crs);
        let mut union: Option<Bbox> = None;
        for ids in fids.chunks(IDS_PER_QUERY) {
            let placeholders = vec!["?"; ids.len()].join(", ");
            let sql = format!(
                "SELECT min(ST_XMin(g)), min(ST_YMin(g)), max(ST_XMax(g)), max(ST_YMax(g)) \
                 FROM (SELECT {expr} AS g FROM {t} WHERE source_layer = ? AND {} AND \
                 (z, x, y) IN (SELECT z, x, y FROM {fetched} WHERE {} AND \
                 epoch_us(fetched_at) <= {}) AND fid IN ({placeholders})) \
                 WHERE g IS NOT NULL AND NOT ST_IsEmpty(g)",
                scope.range.sql(""),
                scope.range.sql(""),
                scope.as_of_us
            );
            let mut params: Vec<&dyn duckdb::ToSql> = vec![&source_layer];
            params.extend(ids.iter().map(|id| id as &dyn duckdb::ToSql));
            type Extent = (Option<f64>, Option<f64>, Option<f64>, Option<f64>);
            let r: Extent = self.run(|conn| {
                conn.prepare(&sql)?.query_row(params.as_slice(), |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
                })
            })?;
            if let (Some(a), Some(b), Some(c), Some(d)) = r
                && [a, b, c, d].iter().all(|v| v.is_finite())
            {
                let ext = Bbox::new(a, b, c, d);
                match &mut union {
                    Some(u) => u.expand_to_include(&ext),
                    None => union = Some(ext),
                }
            }
        }
        Ok(union)
    }
}

impl Database {
    /// A cache time (`epoch_us` of a `_fetched.fetched_at`, which DuckDB
    /// stores as the local wall time of the machine that fetched it) as
    /// RFC 3339 in UTC: the wall time is read in this connection's time
    /// zone.
    pub fn tile_cache_time_text(&self, epoch_us: i64) -> Result<String, DataError> {
        let utc: i64 = self.run(|conn| {
            conn.query_row(
                &format!("SELECT epoch_us(make_timestamp({epoch_us}::BIGINT)::TIMESTAMPTZ)"),
                [],
                |row| row.get(0),
            )
        })?;
        Ok(rfc3339_utc(utc))
    }
}

/// `epoch_us` (UTC) as RFC 3339, to the microsecond.
fn rfc3339_utc(epoch_us: i64) -> String {
    let seconds = epoch_us.div_euclid(1_000_000);
    let micros = epoch_us.rem_euclid(1_000_000);
    let days = seconds.div_euclid(86_400);
    let secs = seconds.rem_euclid(86_400);
    // H. Hinnant's `civil_from_days`.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{micros:06}Z",
        secs / 3600,
        secs / 60 % 60,
        secs % 60
    )
}

/// A DuckDB `VARCHAR[]` as strings.
fn list_strings(value: duckdb::types::Value) -> Vec<String> {
    match value {
        duckdb::types::Value::List(items) => items
            .into_iter()
            .filter_map(|v| match v {
                duckdb::types::Value::Text(s) => Some(s),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tiles::{TileFeature, decode_mvt, test_tiles, tiles_for_window};
    use serde_json::json;

    fn db() -> Option<Database> {
        match Database::open_in_memory() {
            Ok(db) => Some(db),
            Err(e) => {
                eprintln!("skipping: spatial extension unavailable ({e})");
                None
            }
        }
    }

    const NAME: &str = "__carto_tiles_7a7ab1e5";

    fn coord(z: u8, x: u32, y: u32) -> TileCoord {
        TileCoord::new(z, x, y).unwrap()
    }

    /// One tile with `water` and `roads` features: the tile's z/x/y in each
    /// feature's name, so a row tells where it came from.
    fn tile(c: TileCoord) -> Vec<TileFeature> {
        let tag = format!("{}/{}/{}", c.z, c.x, c.y);
        let mvt = test_tiles::mvt_with(&[
            (
                "water",
                &[
                    (
                        Some(7),
                        "POLYGON ((0 0,4096 0,4096 4096,0 4096,0 0))",
                        json!({"name": format!("lake {tag}"), "depth": 12}),
                    ),
                    (
                        None,
                        "POLYGON ((0 0,1024 0,1024 1024,0 1024,0 0))",
                        json!({"name": format!("pond {tag}"), "depth": 2.5, "fresh": true}),
                    ),
                ],
            ),
            (
                "roads",
                &[(
                    Some(9),
                    "LINESTRING (0 2048,4096 2048)",
                    json!({"name": format!("road {tag}"), "secret": "other layer"}),
                )],
            ),
        ]);
        decode_mvt(&mvt, c.z, c.x, c.y).unwrap()
    }

    /// A shared table with two source layers at zooms 1 and 2.
    fn cache() -> Option<Database> {
        let db = db()?;
        db.tile_table(NAME).unwrap();
        for c in [
            coord(1, 0, 0),
            coord(1, 1, 0),
            coord(2, 0, 0),
            coord(2, 1, 1),
        ] {
            db.insert_tile(NAME, c, &tile(c), 200).unwrap();
        }
        Some(db)
    }

    fn now(db: &Database) -> i64 {
        db.tile_scope_tiles(NAME, TileRange::world(1), None)
            .unwrap()
            .iter()
            .chain(
                db.tile_scope_tiles(NAME, TileRange::world(2), None)
                    .unwrap()
                    .iter(),
            )
            .map(|t| t.fetched_at_us)
            .max()
            .unwrap()
    }

    fn query(filter: Option<&str>) -> TileRowQuery {
        TileRowQuery {
            offset: 0,
            limit: 100,
            sort: None,
            filter: filter.map(str::to_string),
        }
    }

    fn names(rows: &[TileRow]) -> Vec<String> {
        rows.iter()
            .map(|r| {
                serde_json::from_str::<serde_json::Value>(&r.properties).unwrap()["name"]
                    .as_str()
                    .unwrap()
                    .to_string()
            })
            .collect()
    }

    /// A scope reads its source layer, zoom and range only: the zoom 1 water
    /// rows of x 0..=0, never the roads, zoom 2 or the other column. Keys,
    /// source ids and counts are of those rows.
    #[test]
    fn scoped_reads_never_reveal_another_layer_zoom_or_tile() {
        let Some(db) = cache() else { return };
        let as_of = now(&db);
        let scope = TileScope {
            range: TileRange {
                z: 1,
                x0: 0,
                x1: 0,
                y0: 0,
                y1: 1,
            },
            as_of_us: as_of,
        };
        let (keys, truncated) = db.tile_property_columns(NAME, "water", &scope).unwrap();
        assert!(!truncated);
        let keys: Vec<(&str, Vec<&str>, u64)> = keys
            .iter()
            .map(|c| {
                (
                    c.key.as_str(),
                    c.types.iter().map(String::as_str).collect(),
                    c.present,
                )
            })
            .collect();
        assert_eq!(
            keys,
            [
                ("depth", vec!["DOUBLE", "UBIGINT"], 2),
                ("fresh", vec!["BOOLEAN"], 1),
                ("name", vec!["VARCHAR"], 2),
            ]
        );
        let (rows, total) = db
            .query_tile_rows(NAME, "water", &scope, &query(None), &[])
            .unwrap();
        assert_eq!(total, 2);
        let mut seen = names(&rows);
        seen.sort();
        assert_eq!(seen, ["lake 1/0/0", "pond 1/0/0"]);
        assert!(rows.iter().all(|r| r.coord == coord(1, 0, 0)));
        let ids: Vec<Option<u64>> = rows.iter().map(|r| r.source_id).collect();
        assert!(ids.contains(&Some(7)) && ids.contains(&None), "{ids:?}");
        assert_eq!(db.tile_scope_counts(NAME, "water", &scope).unwrap(), (2, 1));
        // Another zoom of the same table: its own rows only.
        let z2 = TileScope {
            range: TileRange::world(2),
            as_of_us: as_of,
        };
        let (rows, _) = db
            .query_tile_rows(NAME, "roads", &z2, &query(None), &[])
            .unwrap();
        assert_eq!(names(&rows), ["road 2/0/0", "road 2/1/1"]);
        // A snapshot before the tiles were stored holds nothing.
        let before = TileScope {
            as_of_us: as_of - 3_600_000_000,
            ..scope
        };
        assert_eq!(
            db.query_tile_rows(NAME, "water", &before, &query(None), &[])
                .unwrap()
                .1,
            0
        );
        assert_eq!(
            db.cached_zooms(NAME).unwrap(),
            [(1, 2), (2, 2)],
            "zooms and their tiles"
        );
        // Lookups are by source layer: a road's fid is not a water feature.
        let road = db
            .query_tile_rows(NAME, "roads", &z2, &query(None), &[])
            .unwrap()
            .0[0]
            .fid;
        assert!(
            db.tile_features_lookup(NAME, "water", &[road])
                .unwrap()
                .is_empty()
        );
        let found = db.tile_features_lookup(NAME, "roads", &[road]).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].coord, coord(2, 0, 0));
        let extent = db
            .tile_features_extent(NAME, "roads", &z2, &[road], "EPSG:3857")
            .unwrap()
            .unwrap();
        let tile = coord(2, 0, 0).bounds();
        assert!(extent.min_x >= tile.min_x - 1.0 && extent.max_x <= tile.max_x + 1.0);
        // Out of scope (zoom 1), the same fid frames nothing.
        assert_eq!(
            db.tile_features_extent(NAME, "roads", &scope, &[road], "EPSG:3857")
                .unwrap(),
            None
        );
    }

    /// The filter sees the scoped rows only: one that reads the cache table
    /// itself (another layer as an oracle), a smuggled statement, a file
    /// read or a parameter is refused before anything runs; a plain one is
    /// written as style SQL is and keeps its rows.
    #[test]
    fn filters_cannot_read_outside_the_scope() {
        let Some(db) = cache() else { return };
        let scope = TileScope {
            range: TileRange::world(1),
            as_of_us: now(&db),
        };
        let run = |filter: &str| {
            db.query_tile_rows(NAME, "water", &scope, &query(Some(filter)), &[])
                .map(|(rows, total)| (names(&rows), total))
        };
        let (rows, total) = run("properties->>'name' LIKE 'lake%'").unwrap();
        assert_eq!(total, 2);
        assert!(rows.iter().all(|n| n.starts_with("lake")));
        assert_eq!(run("source_id = 7").unwrap().1, 2);
        // Rows of the scope may be read again in a subquery.
        assert_eq!(
            run(&format!(
                "fid IN (SELECT fid FROM {TILE_SCOPE_ALIAS} WHERE z = 1)"
            ))
            .unwrap()
            .1,
            4
        );
        for oracle in [
            format!("(SELECT count(*) FROM \"{NAME}\" WHERE source_layer = 'roads') > 0"),
            format!("EXISTS (SELECT 1 FROM {NAME} WHERE properties->>'secret' IS NOT NULL)"),
            format!("(SELECT count(*) FROM \"{NAME}_fetched\") > 0"),
            "true); DROP TABLE x; SELECT (1".to_string(),
            "(SELECT count(*) FROM read_text('/etc/passwd')) > 0".to_string(),
            "(SELECT max(estimated_size) FROM duckdb_tables()) > 0".to_string(),
            "EXISTS (SELECT 1 FROM duckdb_columns() WHERE column_name = 'secret')".to_string(),
            "fid = ?".to_string(),
        ] {
            let error = run(&oracle).unwrap_err();
            assert!(matches!(error, DataError::Db(_)), "{oracle}: {error}");
            assert!(
                db.check_tile_filter(NAME, "water", &scope, &oracle)
                    .is_err(),
                "{oracle}"
            );
        }
        let error = run("true); DROP TABLE x; SELECT (1")
            .unwrap_err()
            .to_string();
        assert!(error.contains("Multiple statements"), "{error}");
        assert!(
            db.check_tile_filter(NAME, "water", &scope, "geom IS NULL")
                .is_err()
        );
        assert!(db.check_tile_filter(NAME, "water", &scope, "z = 1").is_ok());
        assert!(
            db.check_tile_filter(NAME, "water", &scope, "z IN (SELECT * FROM range(3))")
                .is_ok(),
            "row generators stay usable"
        );
        assert_eq!(db.cached_zooms(NAME).unwrap().len(), 2, "nothing dropped");
    }

    /// Sorting by a sparse, mixed key: numbers numerically, then strings,
    /// then booleans, missing last, ties in (z, x, y, fid) order; pages of
    /// any size concatenate to the whole order without overlap.
    #[test]
    fn mixed_and_sparse_sorts_page_without_overlap() {
        let Some(db) = db() else { return };
        db.tile_table(NAME).unwrap();
        let values = [
            json!({"v": 10}),
            json!({"v": "b"}),
            json!({"v": 2.5}),
            json!({}),
            json!({"v": true}),
            json!({"v": "a"}),
            json!({"v": 18446744073709551615u64}),
            json!({"v": -3}),
            json!({"w": 1}),
            json!({"v": false}),
        ];
        let features: Vec<(Option<u64>, &str, serde_json::Value)> = values
            .iter()
            .map(|v| (None, "POINT (100 100)", v.clone()))
            .collect();
        let mvt = test_tiles::mvt_with(&[("places", &features)]);
        let c = coord(3, 2, 2);
        db.insert_tile(NAME, c, &decode_mvt(&mvt, 3, 2, 2).unwrap(), 200)
            .unwrap();
        let scope = TileScope {
            range: TileRange::world(3),
            as_of_us: db
                .tile_scope_tiles(NAME, TileRange::world(3), None)
                .unwrap()[0]
                .fetched_at_us,
        };
        let (keys, _) = db.tile_property_columns(NAME, "places", &scope).unwrap();
        let v = keys.iter().find(|k| k.key == "v").unwrap();
        assert_eq!(v.present, 8);
        assert_eq!(
            v.types,
            ["BIGINT", "BOOLEAN", "DOUBLE", "UBIGINT", "VARCHAR"]
        );
        let order = |descending: bool, limit: u32| {
            let mut out = Vec::new();
            let mut offset = 0;
            loop {
                let q = TileRowQuery {
                    offset,
                    limit,
                    sort: Some(SortSpec {
                        column: "v".into(),
                        descending,
                    }),
                    filter: None,
                };
                let (rows, total) = db
                    .query_tile_rows(NAME, "places", &scope, &q, &keys)
                    .unwrap();
                assert_eq!(total, 10);
                if rows.is_empty() {
                    break;
                }
                offset += rows.len() as u64;
                out.extend(rows.into_iter().map(|r| {
                    serde_json::from_str::<serde_json::Value>(&r.properties).unwrap()["v"]
                        .to_string()
                }));
            }
            out
        };
        let ascending = order(false, 1000);
        assert_eq!(
            ascending,
            [
                "-3",
                "2.5",
                "10",
                "18446744073709551615",
                "\"a\"",
                "\"b\"",
                "false",
                "true",
                "null",
                "null"
            ]
        );
        assert_eq!(order(false, 3), ascending, "pages of 3 do not overlap");
        assert_eq!(
            order(true, 4),
            [
                "18446744073709551615",
                "10",
                "2.5",
                "-3",
                "\"b\"",
                "\"a\"",
                "true",
                "false",
                "null",
                "null"
            ]
        );
        let error = db
            .query_tile_rows(
                NAME,
                "places",
                &scope,
                &TileRowQuery {
                    sort: Some(SortSpec {
                        column: "nope".into(),
                        descending: false,
                    }),
                    ..query(None)
                },
                &keys,
            )
            .unwrap_err();
        assert!(error.to_string().contains("no property “nope”"), "{error}");
    }

    /// A cache from before #273 (no `source_id`, `pinned` or `source_ids`)
    /// and a table never made read without any schema change.
    #[test]
    fn old_and_missing_caches_read_without_ddl() {
        let Some(db) = db() else { return };
        let name = "__carto_tiles_01d0ca5e";
        db.execute_batch(&format!(
            "CREATE TABLE \"{name}\" (z INTEGER, x INTEGER, y INTEGER, source_layer VARCHAR, fid BIGINT, geom GEOMETRY('EPSG:3857'), properties JSON);
             CREATE INDEX \"{name}_geom_idx\" ON \"{name}\" USING RTREE (geom);
             CREATE TABLE \"{name}_fetched\" (z INTEGER, x INTEGER, y INTEGER, fetched_at TIMESTAMP, status SMALLINT, PRIMARY KEY (z, x, y));
             ALTER TABLE \"{name}_fetched\" ADD COLUMN geometry_version UTINYINT DEFAULT 0;
             INSERT INTO \"{name}\" VALUES (0, 0, 0, 'water', 1, ST_Point(0, 0)::GEOMETRY('EPSG:3857'), '{{\"class\":\"ocean\"}}');
             INSERT INTO \"{name}_fetched\" VALUES (0, 0, 0, current_timestamp, 200, 1);"
        ))
        .unwrap();
        let describe = |n: &str| db.describe(n).unwrap();
        let before = (describe(name), describe(&format!("{name}_fetched")));
        let tiles = db
            .tile_scope_tiles(name, TileRange::world(0), None)
            .unwrap();
        assert_eq!(tiles.len(), 1);
        assert!(!tiles[0].source_ids && !tiles[0].pinned);
        let scope = TileScope {
            range: TileRange::world(0),
            as_of_us: tiles[0].fetched_at_us,
        };
        let (rows, total) = db
            .query_tile_rows(
                name,
                "water",
                &scope,
                &query(Some("properties->>'class' = 'ocean'")),
                &[],
            )
            .unwrap();
        assert_eq!((rows.len(), total), (1, 1));
        assert_eq!(rows[0].source_id, None);
        assert_eq!(
            db.tile_property_columns(name, "water", &scope)
                .unwrap()
                .0
                .len(),
            1
        );
        assert_eq!(
            db.tile_features_lookup(name, "water", &[1]).unwrap().len(),
            1
        );
        assert_eq!(
            (describe(name), describe(&format!("{name}_fetched"))),
            before,
            "no schema change"
        );
        let never = "__carto_tiles_00000000";
        assert!(
            db.tile_scope_tiles(never, TileRange::world(0), None)
                .unwrap()
                .is_empty()
        );
        assert!(db.cached_zooms(never).unwrap().is_empty());
        assert_eq!(
            db.query_tile_rows(never, "water", &scope, &query(Some("z = 0")), &[])
                .unwrap()
                .1,
            0
        );
        assert!(
            db.query_tile_rows(
                never,
                "water",
                &scope,
                &query(Some("true); DROP TABLE x; SELECT (1")),
                &[]
            )
            .is_err(),
            "the filter is guarded even with nothing cached"
        );
        assert!(describe(never).is_empty(), "no table made");
    }

    #[test]
    fn cache_times_read_as_utc() {
        assert_eq!(rfc3339_utc(0), "1970-01-01T00:00:00.000000Z");
        assert_eq!(
            rfc3339_utc(1_761_400_000_123_456),
            "2025-10-25T13:46:40.123456Z"
        );
        let Some(db) = db() else { return };
        let text = db.tile_cache_time_text(1_761_400_000_123_456).unwrap();
        assert!(
            text.ends_with(".123456Z") && text.starts_with("2025-10-2"),
            "{text}"
        );
    }

    /// The exact-zoom range of a window is the rectangle `tiles_for_window`
    /// draws, at any size `tiles_for_window` keeps the zoom for.
    #[test]
    fn window_ranges_match_the_drawn_tiles() {
        for (window, zoom) in [
            (coord(0, 0, 0).bounds(), 2),
            (Bbox::new(-1.0e6, -2.0e6, 3.0e6, 1.0e6), 5),
            (Bbox::new(1.0e5, 1.0e5, 1.5e5, 1.2e5), 12),
        ] {
            let range = tile_range_for_window(window, zoom).unwrap();
            let drawn = tiles_for_window(window, zoom, zoom);
            assert_eq!(TileRange::of(&drawn), Some(range), "{window:?} {zoom}");
            assert_eq!(range.tiles(), drawn.len() as u64);
        }
        assert_eq!(
            tile_range_for_window(coord(0, 0, 0).bounds(), 4),
            Some(TileRange::world(4)),
            "a range past 64 tiles keeps its zoom"
        );
        assert_eq!(
            tile_range_for_window(Bbox::new(3.0e7, 0.0, 4.0e7, 1.0), 3),
            None
        );
    }
}
