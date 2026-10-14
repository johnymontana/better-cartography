//! The attribute table: a layer's rows a page at a time, sorted and
//! filtered with user SQL, and the extent of chosen features (#202).
//!
//! The filter is user input pasted into the query, so it is guarded as
//! style SQL is ([`one_select`]): DuckDB's parser must find each statement
//! built from it to be exactly one `SELECT` before anything runs, and the
//! statement is then prepared and run with no parameters. Nothing here
//! writes: a filter that would end the query and start another (`true);
//! DROP TABLE t; SELECT (1`) is `Multiple statements provided`, and the
//! table is untouched.

use carto_core::Bbox;

use crate::db::{NO_PARAMETERS, failure, one_select, transform_expr};
use crate::{ColumnInfo, DataError, Database, quote_ident};

/// The most rows [`Database::query_table`] returns in one page.
pub const MAX_PAGE_ROWS: u32 = 1000;

/// Ids [`Database::features_extent`] binds per statement.
const IDS_PER_QUERY: usize = 1000;

/// Which page of a table [`Database::query_table`] reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableQuery {
    /// Rows skipped before the page, in the sorted and filtered order.
    pub offset: u64,
    /// Rows in the page, 1 to [`MAX_PAGE_ROWS`].
    pub limit: u32,
    /// The column to sort by; table (`rowid`) order when `None`.
    pub sort: Option<SortSpec>,
    /// A SQL condition on the table's columns, as a rule's filter is
    /// written (`POP_EST > 1e8`); blank or `None` keeps every row.
    pub filter: Option<String>,
}

impl Default for TableQuery {
    fn default() -> Self {
        TableQuery {
            offset: 0,
            limit: 100,
            sort: None,
            filter: None,
        }
    }
}

/// A sort column and direction. `NULL`s sort last either way, and rows with
/// equal values keep table order, so that pages do not overlap.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SortSpec {
    pub column: String,
    pub descending: bool,
}

/// One page of a table, from [`Database::query_table`].
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct TablePage {
    /// The table's columns in order, the geometry column left out: one
    /// [`TableRow::cells`] entry each.
    pub columns: Vec<ColumnInfo>,
    pub rows: Vec<TableRow>,
    /// Rows matching the filter, over all pages.
    pub total: i64,
}

/// One row of a [`TablePage`].
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct TableRow {
    /// The engine's feature id, the row's `rowid`.
    pub feature_id: i64,
    pub cells: Vec<CellValue>,
}

/// A cell of a [`TablePage`], read by its column's DuckDB type.
#[derive(Debug, Clone, PartialEq)]
pub enum CellValue {
    Null,
    /// `BOOLEAN`.
    Boolean(bool),
    /// `TINYINT` to `BIGINT` and the unsigned types up to `UINTEGER`.
    Integer(i64),
    /// `FLOAT`, `DOUBLE` and `DECIMAL`.
    Real(f64),
    /// `VARCHAR`.
    Text(String),
    /// Any other type as DuckDB writes it as text: dates and times, lists,
    /// structs, blobs, and the integers too wide for an `i64` (`UBIGINT`,
    /// `HUGEINT`), exactly.
    Other(String),
}

/// A cell as the agent reads it (#505): the plain JSON scalar, `null`, a
/// boolean, an integer, a number or a string; [`CellValue::Other`] is its
/// text.
impl serde::Serialize for CellValue {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            CellValue::Null => s.serialize_unit(),
            CellValue::Boolean(b) => s.serialize_bool(*b),
            CellValue::Integer(i) => s.serialize_i64(*i),
            CellValue::Real(r) => s.serialize_f64(*r),
            CellValue::Text(t) | CellValue::Other(t) => s.serialize_str(t),
        }
    }
}

/// How a column is read into a [`CellValue`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CellKind {
    Boolean,
    Integer,
    Real,
    Text,
    Other,
}

impl CellKind {
    fn of(data_type: &str) -> Self {
        let t = data_type.trim().to_ascii_uppercase();
        match t.as_str() {
            "BOOLEAN" => CellKind::Boolean,
            "TINYINT" | "SMALLINT" | "INTEGER" | "BIGINT" | "UTINYINT" | "USMALLINT"
            | "UINTEGER" => CellKind::Integer,
            "FLOAT" | "DOUBLE" => CellKind::Real,
            "VARCHAR" => CellKind::Text,
            _ if t.starts_with("DECIMAL") => CellKind::Real,
            _ => CellKind::Other,
        }
    }

    /// The select-list expression that reads `column` (quoted and
    /// qualified) as this kind.
    fn select(self, column: &str) -> String {
        match self {
            CellKind::Boolean | CellKind::Text => column.to_string(),
            CellKind::Integer => format!("CAST({column} AS BIGINT)"),
            CellKind::Real => format!("CAST({column} AS DOUBLE)"),
            CellKind::Other => format!("CAST({column} AS VARCHAR)"),
        }
    }

    fn read(self, row: &duckdb::Row<'_>, index: usize) -> duckdb::Result<CellValue> {
        Ok(match self {
            CellKind::Boolean => row.get::<_, Option<bool>>(index)?.map(CellValue::Boolean),
            CellKind::Integer => row.get::<_, Option<i64>>(index)?.map(CellValue::Integer),
            CellKind::Real => row.get::<_, Option<f64>>(index)?.map(CellValue::Real),
            CellKind::Text => row.get::<_, Option<String>>(index)?.map(CellValue::Text),
            CellKind::Other => row.get::<_, Option<String>>(index)?.map(CellValue::Other),
        }
        .unwrap_or(CellValue::Null))
    }
}

/// ` WHERE (<filter>\n)` for a filter that holds anything, else nothing. The
/// line break ends a `--` comment in the filter before the parenthesis.
fn where_clause(filter: Option<&str>) -> String {
    match filter.map(str::trim).filter(|f| !f.is_empty()) {
        Some(f) => format!(" WHERE ({f}\n)"),
        None => String::new(),
    }
}

impl Database {
    /// One page of `table`'s rows: every column but `geometry_column`, read
    /// by type ([`CellValue`]), with each row's `rowid` as its feature id,
    /// and the number of rows the filter keeps. Sorted by
    /// [`TableQuery::sort`] (`NULL`s last, ties in table order), else in
    /// table order.
    ///
    /// Two statements run, the page and the count, each only once DuckDB's
    /// parser has found it one `SELECT` ([`one_select`]) and preparing it
    /// has bound it with no parameters: a filter DuckDB cannot parse or
    /// bind is refused in DuckDB's words (`Binder Error: Referenced column
    /// "POP" not found…`), as a style filter is, and a smuggled statement
    /// is `Multiple statements provided` before anything runs. A sort
    /// column the table lacks, or a [`TableQuery::limit`] outside 1 to
    /// [`MAX_PAGE_ROWS`], is refused before any query.
    pub fn query_table(
        &self,
        table: &str,
        geometry_column: &str,
        query: &TableQuery,
    ) -> Result<TablePage, DataError> {
        if !(1..=MAX_PAGE_ROWS).contains(&query.limit) {
            return Err(DataError::Other(format!(
                "a page holds 1 to {MAX_PAGE_ROWS} rows, not {}",
                query.limit
            )));
        }
        let columns: Vec<ColumnInfo> = self
            .describe(table)?
            .into_iter()
            .filter(|c| c.name != geometry_column)
            .collect();
        let t = quote_ident(table);
        let qualified = |column: &str| format!("{t}.{}", quote_ident(column));
        let order = match &query.sort {
            None => format!("{t}.rowid"),
            Some(sort) => {
                if !columns.iter().any(|c| c.name == sort.column) {
                    return Err(DataError::Other(format!(
                        "no column “{}” in {table} to sort by",
                        sort.column
                    )));
                }
                format!(
                    "{} {} NULLS LAST, {t}.rowid",
                    qualified(&sort.column),
                    if sort.descending { "DESC" } else { "ASC" }
                )
            }
        };
        let kinds: Vec<CellKind> = columns.iter().map(|c| CellKind::of(&c.data_type)).collect();
        let mut select = vec![format!("{t}.rowid")];
        select.extend(
            columns
                .iter()
                .zip(&kinds)
                .map(|(c, kind)| kind.select(&qualified(&c.name))),
        );
        let filter = where_clause(query.filter.as_deref());
        let page_sql = format!(
            "SELECT {} FROM {t}{filter} ORDER BY {order} LIMIT {} OFFSET {}",
            select.join(", "),
            query.limit,
            query.offset
        );
        let count_sql = format!("SELECT count(*) FROM {t}{filter}");
        let parser = self.parser()?;
        one_select(parser, &page_sql, 0, &[table])?;
        one_select(parser, &count_sql, 0, &[table])?;
        let rows = self.run(|conn| {
            let mut stmt = prepare_read(conn, &page_sql)?;
            let rows = stmt.query_map([], |r| {
                let mut cells = Vec::with_capacity(kinds.len());
                for (i, kind) in kinds.iter().enumerate() {
                    cells.push(kind.read(r, i + 1)?);
                }
                Ok(TableRow {
                    feature_id: r.get(0)?,
                    cells,
                })
            })?;
            rows.collect::<duckdb::Result<Vec<_>>>()
        })?;
        let total = self.run(|conn| prepare_read(conn, &count_sql)?.query_row([], |r| r.get(0)))?;
        Ok(TablePage {
            columns,
            rows,
            total,
        })
    }

    /// Check a [`TableQuery::filter`] for `table` without running it, as
    /// [`query_table`](Self::query_table) would: the guard
    /// ([`one_select`]) and preparing `SELECT 1 FROM <table> WHERE
    /// (<filter>)`. A refusal is the [`DataError::Db`] the query would meet.
    /// Unlike a style filter's check it knows nothing of the render, so
    /// `view_bbox` and `scale_denominator` are unknown columns here.
    pub fn check_filter(&self, table: &str, filter: &str) -> Result<(), DataError> {
        let sql = format!(
            "SELECT 1 FROM {}{}",
            quote_ident(table),
            where_clause(Some(filter))
        );
        one_select(self.parser()?, &sql, 0, &[table])?;
        self.run(|conn| prepare_read(conn, &sql).map(drop))
    }

    /// The extent of the features of `table` whose `rowid` is in
    /// `feature_ids`, reprojected from `source_crs` to `target_crs` as
    /// [`extent_transformed`](Self::extent_transformed) does a whole
    /// table's; `None` when none of them is found or has a geometry on the
    /// map. The ids are bound as parameters, a thousand per statement.
    pub fn features_extent(
        &self,
        table: &str,
        geometry_column: &str,
        feature_ids: &[i64],
        source_crs: &str,
        target_crs: &str,
    ) -> Result<Option<Bbox>, DataError> {
        let (t, g) = (quote_ident(table), quote_ident(geometry_column));
        let expr = transform_expr(&g, source_crs, target_crs);
        let mut union: Option<Bbox> = None;
        for ids in feature_ids.chunks(IDS_PER_QUERY) {
            let placeholders = vec!["?"; ids.len()].join(", ");
            let sql = format!(
                "SELECT min(ST_XMin(g)), min(ST_YMin(g)), max(ST_XMax(g)), max(ST_YMax(g)) \
                 FROM (SELECT {expr} AS g FROM {t} WHERE rowid IN ({placeholders})) \
                 WHERE g IS NOT NULL AND NOT ST_IsEmpty(g)"
            );
            type Extent = (Option<f64>, Option<f64>, Option<f64>, Option<f64>);
            let r: Extent = self.run(|conn| {
                conn.prepare(&sql)?
                    .query_row(duckdb::params_from_iter(ids), |r| {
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

    /// The `rowid`s of the features of `table` that `probe` hits, in
    /// ascending order: the geometry is reprojected from `source_crs` to
    /// `target_crs` (the map CRS, where the probe's coordinates are) as
    /// [`features_extent`](Self::features_extent) reprojects it, then a
    /// point probe keeps the features within its tolerance of the point
    /// (`ST_DWithin`) and a rectangle the features that intersect it
    /// (`ST_Intersects`). At most `limit + 1` ids are returned, so that a
    /// caller keeping `limit` knows more were found. The probe and the limit
    /// are bound as parameters.
    ///
    /// Only the features that can reach the probe are reprojected and
    /// tested: the probe's rectangle, padded, is mapped into the layer's CRS
    /// as a render maps its view ([`layer_window`](crate::layer_window)), and
    /// DuckDB answers `ST_Intersects` of the column and that constant
    /// rectangle from the table's R-tree index. A probe the window cannot be
    /// mapped for (one reaching beyond the map projection's valid area)
    /// reprojects and tests every row, as a render of such a view reads the
    /// whole table.
    pub fn features_at(
        &self,
        table: &str,
        geometry_column: &str,
        probe: FeatureProbe,
        source_crs: &str,
        target_crs: &str,
        limit: usize,
    ) -> Result<Vec<i64>, DataError> {
        let (sql, params) = features_at_sql(table, geometry_column, probe, source_crs, target_crs);
        let limit = i64::try_from(limit.saturating_add(1)).unwrap_or(i64::MAX);
        let mut bound: Vec<&dyn duckdb::ToSql> =
            params.iter().map(|v| v as &dyn duckdb::ToSql).collect();
        bound.push(&limit);
        self.run(|conn| {
            conn.prepare(&sql)?
                .query_map(bound.as_slice(), |r| r.get::<_, i64>(0))?
                .collect()
        })
    }
}

/// [`Database::features_at`]'s statement and its parameters before the
/// limit, its last `?`.
fn features_at_sql(
    table: &str,
    geometry_column: &str,
    probe: FeatureProbe,
    source_crs: &str,
    target_crs: &str,
) -> (String, Vec<f64>) {
    {
        let (t, g) = (quote_ident(table), quote_ident(geometry_column));
        let expr = transform_expr(&g, source_crs, target_crs);
        let (test, params): (&str, Vec<f64>) = match probe {
            FeatureProbe::Point { x, y, tolerance } => (
                "ST_DWithin(g::GEOMETRY, ST_Point(?, ?), ?)",
                vec![x, y, tolerance],
            ),
            FeatureProbe::Rect(b) => (
                "ST_Intersects(g::GEOMETRY, ST_MakeEnvelope(?, ?, ?, ?))",
                vec![b.min_x, b.min_y, b.max_x, b.max_y],
            ),
        };
        let window = probe_window(probe)
            .and_then(|rect| crate::layer_window(rect, source_crs, target_crs))
            .map(|w| {
                let d = |v: f64| format!("{v:e}");
                // Literals, not parameters: the index scan needs a constant.
                // The window is a materialized CTE of its own: inlined, the
                // `ORDER BY rowid LIMIT` becomes a late-materialization join
                // that scans the table instead.
                format!(
                    " WHERE ST_Intersects({g}, ST_MakeEnvelope({}, {}, {}, {}))",
                    d(w.min_x),
                    d(w.min_y),
                    d(w.max_x),
                    d(w.max_y)
                )
            })
            .unwrap_or_default();
        let sql = format!(
            "WITH near AS MATERIALIZED (SELECT rowid AS id, {g} FROM {t}{window}) \
             SELECT id FROM (SELECT id, {expr} AS g FROM near) \
             WHERE g IS NOT NULL AND NOT ST_IsEmpty(g) AND {test} \
             ORDER BY id LIMIT ?"
        );
        (sql, params)
    }
}

/// The rectangle in the map CRS that holds everything `probe` can hit,
/// padded well past the last digits GDAL's PROJ and DuckDB's may differ in
/// (and so that a point has an area); `None` when it is not finite.
fn probe_window(probe: FeatureProbe) -> Option<Bbox> {
    let rect = match probe {
        FeatureProbe::Point { x, y, tolerance } => {
            let t = tolerance.max(0.0);
            Bbox::new(x - t, y - t, x + t, y + t)
        }
        FeatureProbe::Rect(b) => b,
    };
    let reach = [rect.min_x, rect.min_y, rect.max_x, rect.max_y]
        .iter()
        .fold(1.0_f64, |m, v| m.max(v.abs()));
    let pad = rect.width().max(rect.height()) / 16.0 + reach * 1e-6;
    let padded = Bbox::new(
        rect.min_x - pad,
        rect.min_y - pad,
        rect.max_x + pad,
        rect.max_y + pad,
    );
    [padded.min_x, padded.min_y, padded.max_x, padded.max_y]
        .iter()
        .all(|v| v.is_finite())
        .then_some(padded)
}

/// What [`Database::features_at`] looks for, in the map CRS.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FeatureProbe {
    /// Features within `tolerance` map units of the point (0: under it).
    Point { x: f64, y: f64, tolerance: f64 },
    /// Features that intersect the rectangle.
    Rect(Bbox),
}

/// Prepare `sql`, which [`one_select`] has passed with no parameters. A
/// `SELECT` the serializer cannot write passes `one_select` without its
/// parameters counted, so the prepared statement's count is checked too.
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    /// Five strips with names, populations (one `NULL`) and a geometry,
    /// imported into a fresh database.
    const STRIPS: &str = r#"{"type":"FeatureCollection","features":[
      {"type":"Feature","properties":{"name":"b","pop":30},"geometry":{"type":"Polygon","coordinates":[[[0,0],[1,0],[1,1],[0,1],[0,0]]]}},
      {"type":"Feature","properties":{"name":"d","pop":10},"geometry":{"type":"Polygon","coordinates":[[[2,0],[3,0],[3,1],[2,1],[2,0]]]}},
      {"type":"Feature","properties":{"name":"a","pop":null},"geometry":{"type":"Polygon","coordinates":[[[4,0],[5,0],[5,1],[4,1],[4,0]]]}},
      {"type":"Feature","properties":{"name":null,"pop":20},"geometry":{"type":"Polygon","coordinates":[[[6,0],[7,0],[7,1],[6,1],[6,0]]]}},
      {"type":"Feature","properties":{"name":"c","pop":40},"geometry":{"type":"Polygon","coordinates":[[[8,0],[9,0],[9,1],[8,1],[8,0]]]}}
    ]}"#;

    fn strips() -> Option<(Database, tempfile::TempDir)> {
        let db = match Database::open_in_memory() {
            Ok(db) => db,
            Err(e) => {
                eprintln!("skipping: spatial extension unavailable ({e})");
                return None;
            }
        };
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("strips.geojson");
        std::fs::write(&path, STRIPS).unwrap();
        db.import_vector(&path, "strips").unwrap();
        Some((db, tmp))
    }

    fn page(db: &Database, query: TableQuery) -> Result<TablePage, DataError> {
        db.query_table("strips", "geom", &query)
    }

    fn sorted(column: &str, descending: bool) -> TableQuery {
        TableQuery {
            sort: Some(SortSpec {
                column: column.into(),
                descending,
            }),
            ..TableQuery::default()
        }
    }

    fn ids(page: &TablePage) -> Vec<i64> {
        page.rows.iter().map(|r| r.feature_id).collect()
    }

    #[test]
    fn pages_hold_every_column_but_the_geometry() {
        let Some((db, _tmp)) = strips() else {
            return;
        };
        let all = page(&db, TableQuery::default()).unwrap();
        let names: Vec<&str> = all.columns.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["name", "pop"]);
        assert_eq!(all.total, 5);
        assert_eq!(ids(&all), [0, 1, 2, 3, 4], "table order");
        assert_eq!(
            all.rows[0].cells,
            [CellValue::Text("b".into()), CellValue::Integer(30)]
        );
        assert_eq!(all.rows[2].cells[1], CellValue::Null);

        let second = page(
            &db,
            TableQuery {
                offset: 2,
                limit: 2,
                ..TableQuery::default()
            },
        )
        .unwrap();
        assert_eq!(ids(&second), [2, 3]);
        assert_eq!(second.total, 5, "the total counts every page");
        let past = page(
            &db,
            TableQuery {
                offset: 10,
                ..TableQuery::default()
            },
        )
        .unwrap();
        assert!(past.rows.is_empty());
        assert_eq!(past.total, 5);
    }

    #[test]
    fn sorts_put_nulls_last_both_ways() {
        let Some((db, _tmp)) = strips() else {
            return;
        };
        let sort = |column, descending| ids(&page(&db, sorted(column, descending)).unwrap());
        assert_eq!(sort("pop", false), [1, 3, 0, 4, 2]);
        assert_eq!(sort("pop", true), [4, 0, 3, 1, 2]);
        assert_eq!(sort("name", false), [2, 0, 4, 1, 3]);
        assert_eq!(sort("name", true), [1, 4, 0, 2, 3]);

        let err = page(&db, sorted("nope", false)).unwrap_err().to_string();
        assert!(err.contains("no column “nope”"), "{err}");
        let err = page(&db, sorted("geom", false)).unwrap_err().to_string();
        assert!(err.contains("no column “geom”"), "{err}");
    }

    #[test]
    fn filters_count_and_refuse_like_style_filters() {
        let Some((db, _tmp)) = strips() else {
            return;
        };
        let filtered = |f: &str| {
            page(
                &db,
                TableQuery {
                    filter: Some(f.into()),
                    ..sorted("pop", true)
                },
            )
        };
        let p = filtered("pop >= 20").unwrap();
        assert_eq!((ids(&p), p.total), (vec![4, 0, 3], 3));
        // A comment at the end does not swallow the closing parenthesis.
        assert_eq!(filtered("pop >= 20 -- big").unwrap().total, 3);
        assert_eq!(filtered("   ").unwrap().total, 5, "blank keeps all");

        let err = filtered("population > 1").unwrap_err().to_string();
        assert!(err.contains("Binder Error"), "{err}");
        assert!(err.contains("population"), "{err}");
        let err = filtered("pop >").unwrap_err().to_string();
        assert!(err.contains("Parser Error"), "{err}");
        let err = filtered("pop > ?").unwrap_err().to_string();
        assert!(err.contains("SQL can't use query parameters"), "{err}");
        assert!(!err.contains("style SQL"), "{err}");

        assert!(db.check_filter("strips", "pop > 10").is_ok());
        let err = db.check_filter("strips", "nope = 1").unwrap_err();
        assert!(err.to_string().contains("Binder Error"), "{err}");
        // The render's names mean nothing to a table filter.
        assert!(db.check_filter("strips", "view_bbox IS NULL").is_err());
    }

    #[test]
    fn smuggled_statements_run_nothing() {
        let Some((db, _tmp)) = strips() else {
            return;
        };
        let smuggled = TableQuery {
            filter: Some("true); DROP TABLE strips; SELECT (1".into()),
            ..TableQuery::default()
        };
        let (result, statements) = db.statements_run_by(|| page(&db, smuggled)).unwrap();
        let Err(DataError::Db(e)) = result else {
            panic!("{result:?}");
        };
        assert!(matches!(e, duckdb::Error::MultipleStatement), "{e:?}");
        assert!(e.to_string().contains("Multiple statements provided"));
        assert!(
            statements.iter().all(|s| !s.contains("DROP")),
            "{statements:?}"
        );
        let (result, statements) = db
            .statements_run_by(|| db.check_filter("strips", "true); DROP TABLE strips; SELECT (1"))
            .unwrap();
        assert!(matches!(
            result,
            Err(DataError::Db(duckdb::Error::MultipleStatement))
        ));
        assert!(statements.is_empty(), "{statements:?}");
        assert_eq!(db.row_count("strips").unwrap(), 5);

        // A page reads the schema, then runs the two reads and nothing else.
        let (result, statements) = db
            .statements_run_by(|| page(&db, sorted("pop", false)))
            .unwrap();
        result.unwrap();
        assert_eq!(statements.len(), 3, "{statements:?}");
        assert!(statements[1].starts_with("SELECT \"strips\".rowid"));
        assert!(statements[2].starts_with("SELECT count(*)"));
    }

    #[test]
    fn page_sizes_are_one_to_a_thousand() {
        let Some((db, _tmp)) = strips() else {
            return;
        };
        for limit in [0, MAX_PAGE_ROWS + 1] {
            let err = page(
                &db,
                TableQuery {
                    limit,
                    ..TableQuery::default()
                },
            )
            .unwrap_err()
            .to_string();
            assert!(err.contains("1 to 1000"), "{err}");
        }
        for limit in [1, MAX_PAGE_ROWS] {
            let p = page(
                &db,
                TableQuery {
                    limit,
                    ..TableQuery::default()
                },
            )
            .unwrap();
            assert_eq!(p.rows.len(), limit.min(5) as usize);
        }
    }

    #[test]
    fn every_cell_kind_is_read_by_type() {
        let Some((db, _tmp)) = strips() else {
            return;
        };
        db.execute_batch(
            "CREATE TABLE kinds AS SELECT true AS b, CAST(7 AS SMALLINT) AS i, \
             CAST(9000000000 AS BIGINT) AS big, CAST(2.5 AS FLOAT) AS f, \
             CAST(1.25 AS DECIMAL(9, 2)) AS d, 'x' AS s, DATE '2024-01-02' AS day, \
             [1, 2] AS list, CAST(1 AS HUGEINT) AS huge, ST_Point(1, 2) AS geom \
             UNION ALL SELECT NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL;",
        )
        .unwrap();
        let p = db
            .query_table("kinds", "geom", &TableQuery::default())
            .unwrap();
        assert_eq!(p.columns.len(), 9);
        assert_eq!(
            p.rows[0].cells,
            [
                CellValue::Boolean(true),
                CellValue::Integer(7),
                CellValue::Integer(9_000_000_000),
                CellValue::Real(2.5),
                CellValue::Real(1.25),
                CellValue::Text("x".into()),
                CellValue::Other("2024-01-02".into()),
                CellValue::Other("[1, 2]".into()),
                CellValue::Other("1".into()),
            ]
        );
        assert!(p.rows[1].cells.iter().all(|c| *c == CellValue::Null));
        // A date can be sorted and filtered as a date.
        let p = db
            .query_table(
                "kinds",
                "geom",
                &TableQuery {
                    filter: Some("day > DATE '2020-01-01'".into()),
                    sort: Some(SortSpec {
                        column: "day".into(),
                        descending: true,
                    }),
                    ..TableQuery::default()
                },
            )
            .unwrap();
        assert_eq!(p.total, 1);
    }

    #[test]
    fn features_at_finds_points_and_rectangles_in_rowid_order() {
        let Some((db, _tmp)) = strips() else {
            return;
        };
        let at = |probe, target, limit| {
            db.features_at("strips", "geom", probe, "EPSG:4326", target, limit)
                .unwrap()
        };
        let point = |x, y, tolerance| FeatureProbe::Point { x, y, tolerance };
        assert_eq!(at(point(2.5, 0.5, 0.0), "EPSG:4326", 10), [1]);
        // Between two strips: nothing under the point, both within 0.6.
        assert!(at(point(1.5, 0.5, 0.0), "EPSG:4326", 10).is_empty());
        assert_eq!(at(point(1.5, 0.5, 0.6), "EPSG:4326", 10), [0, 1]);
        let rect = FeatureProbe::Rect(Bbox::new(0.5, 0.0, 4.5, 1.0));
        assert_eq!(at(rect, "EPSG:4326", 10), [0, 1, 2]);
        // One more than the limit: the caller sees that more were found.
        assert_eq!(at(rect, "EPSG:4326", 1), [0, 1]);
        assert_eq!(at(rect, "EPSG:4326", 0), [0]);
        assert!(
            at(
                FeatureProbe::Rect(Bbox::new(20.0, 20.0, 21.0, 21.0)),
                "EPSG:4326",
                10
            )
            .is_empty()
        );
        // In another map CRS the probe is in that CRS's units.
        let mercator = db
            .features_extent("strips", "geom", &[2], "EPSG:4326", "EPSG:3857")
            .unwrap()
            .unwrap();
        let (cx, cy) = (
            (mercator.min_x + mercator.max_x) / 2.0,
            (mercator.min_y + mercator.max_y) / 2.0,
        );
        assert_eq!(at(point(cx, cy, 0.0), "EPSG:3857", 10), [2]);
        // (4.5, 0.5) is metres from the origin there: inside the first strip.
        assert_eq!(at(point(4.5, 0.5, 0.0), "EPSG:3857", 10), [0]);
        // A point exactly on a strip's edge, and within a tolerance of it
        // only: the window around the probe keeps them.
        assert_eq!(at(point(1.0, 0.5, 0.0), "EPSG:4326", 10), [0]);
        assert_eq!(at(point(1.25, 0.5, 0.25), "EPSG:4326", 10), [0]);
        // The rows reprojected and tested are those the R-tree index finds
        // near the probe, not the whole table.
        for (probe, target) in [
            (point(2.5, 0.5, 0.0), "EPSG:4326"),
            (point(cx, cy, 0.0), "EPSG:3857"),
            (rect, "EPSG:4326"),
            (rect, "EPSG:8857"),
        ] {
            let (sql, params) = features_at_sql("strips", "geom", probe, "EPSG:4326", target);
            let mut bound: Vec<&dyn duckdb::ToSql> =
                params.iter().map(|v| v as &dyn duckdb::ToSql).collect();
            let limit = 10_i64;
            bound.push(&limit);
            let mut stmt = db.conn().prepare(&format!("EXPLAIN {sql}")).unwrap();
            let plan: Vec<String> = stmt
                .query_map(bound.as_slice(), |r| r.get::<_, String>(1))
                .unwrap()
                .collect::<duckdb::Result<_>>()
                .unwrap();
            let plan = plan.join("\n");
            assert!(
                plan.contains("RTREE_INDEX_SCAN"),
                "{target} {probe:?}: {plan}"
            );
        }
    }

    #[test]
    fn features_extent_covers_the_chosen_features() {
        let Some((db, _tmp)) = strips() else {
            return;
        };
        let extent = |ids: &[i64], target| {
            db.features_extent("strips", "geom", ids, "EPSG:4326", target)
                .unwrap()
        };
        assert_eq!(
            extent(&[1, 3], "EPSG:4326"),
            Some(Bbox::new(2.0, 0.0, 7.0, 1.0))
        );
        assert_eq!(extent(&[99], "EPSG:4326"), None);
        assert_eq!(extent(&[], "EPSG:4326"), None);
        let mercator = extent(&[4], "EPSG:3857").unwrap();
        assert!((mercator.min_x - 890_555.9).abs() < 1.0, "{mercator:?}");
        // More ids than one statement binds: the chunks' extents are joined.
        let many: Vec<i64> = (0..2500).map(|i| if i == 2400 { 0 } else { 4 }).collect();
        assert_eq!(
            extent(&many, "EPSG:4326"),
            Some(Bbox::new(0.0, 0.0, 9.0, 1.0))
        );
    }

    /// Natural Earth's countries: paged, sorted and filtered as the CLI's
    /// acceptance asks. Skipped without the fixtures (`make fixtures`).
    #[test]
    fn natural_earth_countries_page_sort_and_filter() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../testdata/natural-earth/ne_110m_admin_0_countries.geojson");
        if !path.exists() {
            eprintln!("skipped natural_earth_countries_page_sort_and_filter: run `make fixtures`");
            return;
        }
        let Ok(db) = Database::open_in_memory() else {
            return;
        };
        let table = "ne_110m_admin_0_countries";
        db.import_vector(&path, table).unwrap();
        let query = |filter: Option<&str>, limit| {
            db.query_table(
                table,
                "geom",
                &TableQuery {
                    offset: 0,
                    limit,
                    sort: Some(SortSpec {
                        column: "POP_EST".into(),
                        descending: true,
                    }),
                    filter: filter.map(str::to_string),
                },
            )
            .unwrap()
        };
        let name = |p: &TablePage, row: usize| {
            let i = p.columns.iter().position(|c| c.name == "NAME").unwrap();
            match &p.rows[row].cells[i] {
                CellValue::Text(s) => s.clone(),
                other => panic!("{other:?}"),
            }
        };
        let p = query(None, 5);
        assert_eq!(p.total, 177);
        assert_eq!((name(&p, 0), name(&p, 1)), ("China".into(), "India".into()));
        let pop = p.columns.iter().position(|c| c.name == "POP_EST").unwrap();
        assert!(matches!(p.rows[0].cells[pop], CellValue::Real(v) if v > 1e9));
        assert!(!p.columns.iter().any(|c| c.name == "geom"));

        assert_eq!(query(Some("POP_EST > 1e8"), 20).total, 14);
        let africa = query(Some("CONTINENT = 'Africa'"), 3);
        assert_eq!(africa.total, 51);
        assert_eq!(name(&africa, 0), "Nigeria");
    }
}
