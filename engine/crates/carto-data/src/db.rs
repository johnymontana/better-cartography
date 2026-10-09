use std::cell::Cell;
use std::path::Path;

use carto_core::Bbox;
use duckdb::Connection;

use crate::style_query::{CompiledQuery, SlotValue, StyledRow, helper_macros_sql};
use crate::{DataError, quote_ident, quote_literal};

/// The project database: one DuckDB file inside the `.bcarto` package (or
/// in memory for unsaved projects) with the spatial extension loaded and the
/// style helper macros registered.
pub struct Database {
    conn: Connection,
    /// Style-compiled queries run so far; see [`queries_run`](Self::queries_run).
    queries_run: Cell<u64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TableInfo {
    pub name: String,
    pub estimated_rows: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ColumnInfo {
    pub name: String,
    pub data_type: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ImportSummary {
    pub table: String,
    pub rows: i64,
    pub geometry_column: Option<String>,
    /// CRS recorded on the geometry column type, e.g. `EPSG:4326`.
    pub crs: Option<String>,
    /// Extent in the source CRS.
    pub extent: Option<Bbox>,
    /// First feature's geometry type, e.g. `POLYGON`, `MULTIPOLYGON`.
    pub geometry_type: Option<String>,
}

impl Database {
    pub fn open_in_memory() -> Result<Self, DataError> {
        let conn = Connection::open_in_memory()?;
        Self::init(conn)
    }

    pub fn open(path: &Path) -> Result<Self, DataError> {
        let conn = Connection::open(path)?;
        Self::init(conn)
    }

    fn init(conn: Connection) -> Result<Self, DataError> {
        // INSTALL downloads the extension on first use (into ~/.duckdb). Packaged
        // builds set `extension_directory` to the bundle before this runs.
        conn.execute_batch("INSTALL spatial; LOAD spatial;")
            .map_err(|e| {
                DataError::Other(format!("could not load the DuckDB spatial extension: {e}"))
            })?;
        for statement in helper_macros_sql() {
            conn.execute_batch(&statement).map_err(|e| {
                let name = statement
                    .split_once("MACRO ")
                    .and_then(|(_, rest)| rest.split_once('('))
                    .map_or("", |(name, _)| name);
                DataError::Other(format!(
                    "could not register the style SQL macro {name}: {e}"
                ))
            })?;
        }
        Ok(Database {
            conn,
            queries_run: Cell::new(0),
        })
    }

    pub fn conn(&self) -> &Connection {
        &self.conn
    }

    pub fn list_tables(&self) -> Result<Vec<TableInfo>, DataError> {
        let mut stmt = self.conn.prepare(
            "SELECT table_name, estimated_size FROM duckdb_tables() \
             WHERE NOT internal AND database_name = current_database() ORDER BY table_name",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(TableInfo {
                name: r.get(0)?,
                estimated_rows: r.get(1)?,
            })
        })?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    pub fn describe(&self, table: &str) -> Result<Vec<ColumnInfo>, DataError> {
        let mut stmt = self.conn.prepare(
            "SELECT column_name, data_type FROM duckdb_columns() \
             WHERE table_name = ? AND database_name = current_database() ORDER BY column_index",
        )?;
        let rows = stmt.query_map([table], |r| {
            Ok(ColumnInfo {
                name: r.get(0)?,
                data_type: r.get(1)?,
            })
        })?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    pub fn geometry_column(&self, table: &str) -> Result<Option<String>, DataError> {
        Ok(self
            .describe(table)?
            .into_iter()
            .find(|c| is_geometry_type(&c.data_type))
            .map(|c| c.name))
    }

    /// The CRS DuckDB spatial records on a typed geometry column
    /// (`GEOMETRY('EPSG:4326')`), if any.
    pub fn geometry_crs(
        &self,
        table: &str,
        geometry_column: &str,
    ) -> Result<Option<String>, DataError> {
        Ok(self
            .describe(table)?
            .into_iter()
            .find(|c| c.name == geometry_column)
            .and_then(|c| parse_geometry_crs(&c.data_type)))
    }

    pub fn row_count(&self, table: &str) -> Result<i64, DataError> {
        let sql = format!("SELECT count(*) FROM {}", quote_ident(table));
        Ok(self.conn.query_row(&sql, [], |r| r.get(0))?)
    }

    /// Import any OGR-readable vector file into `table` (replacing it) and
    /// build an R-tree index on its geometry column.
    pub fn import_vector(&self, path: &Path, table: &str) -> Result<ImportSummary, DataError> {
        let t = quote_ident(table);
        let p = quote_literal(&path.to_string_lossy());
        self.conn.execute_batch(&format!(
            "CREATE OR REPLACE TABLE {t} AS SELECT * FROM ST_Read({p});"
        ))?;
        let rows = self.row_count(table)?;
        let geometry_column = self.geometry_column(table)?;
        let crs = match &geometry_column {
            Some(g) => self.geometry_crs(table, g)?,
            None => None,
        };
        let (extent, geometry_type) = match &geometry_column {
            Some(g) => {
                let gq = quote_ident(g);
                let idx = quote_ident(&format!("{table}_{g}_rtree"));
                self.conn.execute_batch(&format!(
                    "CREATE INDEX IF NOT EXISTS {idx} ON {t} USING RTREE ({gq});"
                ))?;
                (self.extent(table, g)?, self.geometry_type(table, g)?)
            }
            None => (None, None),
        };
        Ok(ImportSummary {
            table: table.to_string(),
            rows,
            geometry_column,
            crs,
            extent,
            geometry_type,
        })
    }

    /// Extent of a geometry column in its own CRS.
    pub fn extent(&self, table: &str, geometry_column: &str) -> Result<Option<Bbox>, DataError> {
        let (t, g) = (quote_ident(table), quote_ident(geometry_column));
        let sql = format!(
            "SELECT min(ST_XMin({g})), min(ST_YMin({g})), max(ST_XMax({g})), max(ST_YMax({g})) FROM {t}"
        );
        let r: (Option<f64>, Option<f64>, Option<f64>, Option<f64>) =
            self.conn.query_row(&sql, [], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })?;
        Ok(match r {
            (Some(a), Some(b), Some(c), Some(d)) => Some(Bbox::new(a, b, c, d)),
            _ => None,
        })
    }

    /// Check that `ST_Transform`, which uses DuckDB's own PROJ, can project
    /// into `crs`. GDAL accepts spellings that PROJ does not (`EPSGA:4326`,
    /// `CRS:84`, `osgb:BNG`), so a CRS that passes
    /// [`validate_crs`](crate::validate_crs) can still fail here. Transforming
    /// an empty point builds the transformation without depending on where
    /// any coordinate falls.
    pub fn check_crs(&self, crs: &str) -> Result<(), DataError> {
        // A literal, like `transform_expr`, rather than a bound parameter or a
        // `'POINT EMPTY'::GEOMETRY` cast: in the `carto-session` test binary
        // DuckDB fails either of those inside `ST_Transform` with an unknown
        // error, even for a valid CRS.
        let sql = format!(
            "SELECT ST_Transform(ST_GeomFromText('POINT EMPTY'), 'EPSG:4326', {}, true) IS NULL",
            quote_literal(crs)
        );
        self.conn
            .query_row(&sql, [], |_| Ok(()))
            .map_err(|_| DataError::invalid_crs(crs, "DuckDB spatial cannot project into it"))
    }

    /// Extent of a geometry column after reprojection to `target_crs`.
    pub fn extent_transformed(
        &self,
        table: &str,
        geometry_column: &str,
        source_crs: &str,
        target_crs: &str,
    ) -> Result<Option<Bbox>, DataError> {
        if source_crs == target_crs {
            return self.extent(table, geometry_column);
        }
        let (t, g) = (quote_ident(table), quote_ident(geometry_column));
        let expr = transform_expr(&g, source_crs, target_crs);
        let sql = format!(
            "SELECT min(ST_XMin(g)), min(ST_YMin(g)), max(ST_XMax(g)), max(ST_YMax(g)) \
             FROM (SELECT {expr} AS g FROM {t})"
        );
        let r: (Option<f64>, Option<f64>, Option<f64>, Option<f64>) =
            self.conn.query_row(&sql, [], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })?;
        Ok(match r {
            (Some(a), Some(b), Some(c), Some(d)) if a.is_finite() && d.is_finite() => {
                Some(Bbox::new(a, b, c, d))
            }
            _ => None,
        })
    }

    pub fn geometry_type(
        &self,
        table: &str,
        geometry_column: &str,
    ) -> Result<Option<String>, DataError> {
        let (t, g) = (quote_ident(table), quote_ident(geometry_column));
        let sql = format!(
            "SELECT CAST(ST_GeometryType({g}) AS VARCHAR) FROM {t} WHERE {g} IS NOT NULL LIMIT 1"
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let mut rows = stmt.query([])?;
        Ok(match rows.next()? {
            Some(r) => Some(r.get::<_, String>(0)?),
            None => None,
        })
    }

    /// Run any query and return one JSON object per row (column names as keys).
    pub fn query_json(&self, sql: &str) -> Result<Vec<String>, DataError> {
        let inner = sql.trim().trim_end_matches(';');
        let wrapped = format!("SELECT to_json(q) FROM ({inner}) q");
        let mut stmt = self.conn.prepare(&wrapped)?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    /// Execute statements that return nothing (DDL, inserts).
    pub fn execute_batch(&self, sql: &str) -> Result<(), DataError> {
        Ok(self.conn.execute_batch(sql)?)
    }

    /// Run a [style-compiled query](crate::style_query::compile): one row per
    /// feature with its geometry and a value for every SQL property.
    ///
    /// Style SQL is user input, so the query runs as the argument of DuckDB's
    /// `query()` table function: DuckDB parses it as exactly one `SELECT`
    /// (a filter such as `true) ; DROP TABLE t; SELECT (1` is an error, not a
    /// second statement), and a syntax error surfaces while the outer
    /// statement is prepared, where the C API catches every exception, rather
    /// than in statement extraction, where in the engine binaries (#95) it
    /// would abort the process. After a failure a no-op statement clears the
    /// transaction #95 leaves open, so the next query is unaffected.
    pub fn query_styled(&self, query: &CompiledQuery) -> Result<Vec<StyledRow>, DataError> {
        self.queries_run.set(self.queries_run.get() + 1);
        let result = self.run_styled(query);
        if result.is_err() {
            self.recover();
        }
        result
    }

    fn run_styled(&self, query: &CompiledQuery) -> Result<Vec<StyledRow>, DataError> {
        let sql = format!("SELECT * FROM query({})", quote_literal(&query.sql));
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map([], |r| {
            let mut values = Vec::with_capacity(query.slots.len());
            for (i, slot) in query.slots.iter().enumerate() {
                let column = i + 2;
                values.push(if slot.property.is_color() {
                    r.get::<_, Option<String>>(column)?.map(SlotValue::Text)
                } else {
                    r.get::<_, Option<f64>>(column)?.map(SlotValue::Number)
                });
            }
            Ok(StyledRow {
                feature_id: r.get(0)?,
                geojson: r.get(1)?,
                values,
            })
        })?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    /// Bring the connection back to a clean state after a failed statement.
    ///
    /// In the binaries that link the whole engine, DuckDB's `catch
    /// (std::exception &)` blocks miss (#95), so a statement that fails while
    /// it is prepared leaves its auto-commit transaction open and the next
    /// statement fails while DuckDB cleans that up. A no-op statement absorbs
    /// that failure; where exceptions work it simply succeeds.
    fn recover(&self) {
        for _ in 0..2 {
            if self.conn.query_row("SELECT 1", [], |_| Ok(())).is_ok() {
                return;
            }
        }
    }

    /// How many [`query_styled`](Self::query_styled) calls this connection
    /// has made, failed ones included. A scene build makes one per visible
    /// vector layer when its style's SQL is valid; tests check that here.
    pub fn queries_run(&self) -> u64 {
        self.queries_run.get()
    }

    /// Copy every table into a new database file (used when an in-memory
    /// project is saved into a package for the first time, or on Save As).
    pub fn copy_to_file(&self, path: &Path) -> Result<(), DataError> {
        let current: String = self
            .conn
            .query_row("SELECT current_database()", [], |r| r.get(0))?;
        let p = quote_literal(&path.to_string_lossy());
        let cur = quote_ident(&current);
        self.conn.execute_batch(&format!(
            "ATTACH {p} AS __copy_target; COPY FROM DATABASE {cur} TO __copy_target; DETACH __copy_target;"
        ))?;
        Ok(())
    }
}

/// Projections with a finite valid latitude range. Geographic sources are
/// clipped to it before `ST_Transform`, otherwise polygons touching the poles
/// project to enormous coordinates (Antarctica in Web Mercator). M1 replaces
/// this with clipping to each projection's valid domain from PROJ metadata.
fn clip_envelope(source_crs: &str, target_crs: &str) -> Option<[f64; 4]> {
    const MERCATOR_LAT: f64 = 85.0511;
    let geographic = is_geographic(source_crs);
    let mercator = matches!(
        target_crs.to_ascii_uppercase().as_str(),
        "EPSG:3857" | "EPSG:900913" | "EPSG:3395"
    );
    (geographic && mercator).then_some([-180.0, -MERCATOR_LAT, 180.0, MERCATOR_LAT])
}

/// Whether `crs` is one of the common geographic (longitude/latitude, in
/// degrees) CRSs: WGS 84, NAD83, ETRS89 or OGC:CRS84. A fixed list, not a
/// PROJ lookup.
pub fn is_geographic(crs: &str) -> bool {
    matches!(
        crs.trim().to_ascii_uppercase().as_str(),
        "EPSG:4326" | "EPSG:4269" | "EPSG:4258" | "OGC:CRS84"
    )
}

/// SQL that reprojects `geom_sql` from `source_crs` to `target_crs`, clipping
/// first when the projection needs it.
pub(crate) fn transform_expr(geom_sql: &str, source_crs: &str, target_crs: &str) -> String {
    if source_crs == target_crs {
        return geom_sql.to_string();
    }
    let clipped = match clip_envelope(source_crs, target_crs) {
        Some([x0, y0, x1, y1]) => {
            format!("ST_Intersection({geom_sql}, ST_MakeEnvelope({x0}, {y0}, {x1}, {y1}))")
        }
        None => geom_sql.to_string(),
    };
    format!(
        "ST_Transform({clipped}, {}, {}, true)",
        quote_literal(source_crs),
        quote_literal(target_crs)
    )
}

fn is_geometry_type(data_type: &str) -> bool {
    data_type
        .trim()
        .to_ascii_uppercase()
        .starts_with("GEOMETRY")
}

/// `GEOMETRY('EPSG:4326')` → `Some("EPSG:4326")`; plain `GEOMETRY` → `None`.
fn parse_geometry_crs(data_type: &str) -> Option<String> {
    let inner = data_type.trim().strip_prefix("GEOMETRY")?.trim();
    let inner = inner.strip_prefix('(')?.strip_suffix(')')?.trim();
    let inner = inner.trim_matches('\'').trim();
    (!inner.is_empty()).then(|| inner.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::style_query::{RenderParams, TableSource, compile};
    use carto_core::{
        Color, Expr, FillSymbol, Rule, StrokeSymbol, Symbol, SymbolLayer, VectorStyle,
    };
    use std::io::Write;

    #[test]
    fn mercator_sources_are_clipped() {
        assert!(clip_envelope("EPSG:4326", "EPSG:3857").is_some());
        assert!(clip_envelope("EPSG:4326", "EPSG:8857").is_none());
        assert!(clip_envelope("EPSG:2056", "EPSG:3857").is_none());
        assert_eq!(
            transform_expr("\"geom\"", "EPSG:4326", "EPSG:4326"),
            "\"geom\""
        );
        assert!(
            transform_expr("\"geom\"", "EPSG:4326", "EPSG:3857")
                .starts_with("ST_Transform(ST_Intersection(")
        );
    }

    #[test]
    fn geometry_type_parsing() {
        assert!(is_geometry_type("GEOMETRY"));
        assert!(is_geometry_type("GEOMETRY('EPSG:4326')"));
        assert!(!is_geometry_type("VARCHAR"));
        assert_eq!(
            parse_geometry_crs("GEOMETRY('EPSG:4326')").as_deref(),
            Some("EPSG:4326")
        );
        assert_eq!(parse_geometry_crs("GEOMETRY"), None);
    }

    fn spatial_available() -> Option<Database> {
        match Database::open_in_memory() {
            Ok(db) => Some(db),
            Err(e) => {
                eprintln!("skipping: spatial extension unavailable ({e})");
                None
            }
        }
    }

    const GEOJSON: &str = r#"{"type":"FeatureCollection","features":[
      {"type":"Feature","properties":{"name":"A","pop":10},"geometry":{"type":"Polygon","coordinates":[[[0,0],[10,0],[10,10],[0,10],[0,0]]]}},
      {"type":"Feature","properties":{"name":"B","pop":20},"geometry":{"type":"Polygon","coordinates":[[[20,20],[30,20],[30,30],[20,30],[20,20]]]}}
    ]}"#;

    #[test]
    fn import_geojson_and_query() {
        let Some(db) = spatial_available() else {
            return;
        };
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("squares.geojson");
        std::fs::File::create(&path)
            .unwrap()
            .write_all(GEOJSON.as_bytes())
            .unwrap();

        let s = db.import_vector(&path, "squares").unwrap();
        assert_eq!(s.rows, 2);
        assert_eq!(s.geometry_column.as_deref(), Some("geom"));
        assert_eq!(s.crs.as_deref(), Some("EPSG:4326"));
        assert_eq!(s.extent, Some(Bbox::new(0.0, 0.0, 30.0, 30.0)));
        assert_eq!(s.geometry_type.as_deref(), Some("POLYGON"));

        let tables = db.list_tables().unwrap();
        assert_eq!(tables[0].name, "squares");
        let json = db
            .query_json("SELECT name, pop FROM squares ORDER BY pop")
            .unwrap();
        assert_eq!(json[0], r#"{"name":"A","pop":10}"#);

        let style = VectorStyle::default_polygon();
        let feats = db
            .query_styled(&compile(&style.rules[0], &SQUARES, &params("EPSG:3857")))
            .unwrap();
        assert_eq!(feats.len(), 2);
        assert!(feats[0].geojson.starts_with(r#"{"type":"Polygon""#));
        assert!(feats[0].values.is_empty());
        assert_eq!(db.queries_run(), 1);

        let ext = db
            .extent_transformed("squares", "geom", "EPSG:4326", "EPSG:3857")
            .unwrap()
            .unwrap();
        assert!(ext.min_x.abs() < 1.0 && ext.max_x > 3_000_000.0);
    }

    const SQUARES: TableSource = TableSource {
        table: "squares",
        geometry_column: "geom",
        crs: "EPSG:4326",
    };

    fn params(target_crs: &str) -> RenderParams<'_> {
        RenderParams {
            target_crs,
            scale_denominator: 2e7,
            view_bbox: Bbox::new(0.0, 0.0, 30.0, 30.0),
        }
    }

    /// The squares table, imported into a fresh database.
    fn squares() -> Option<(Database, tempfile::TempDir)> {
        let db = spatial_available()?;
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("squares.geojson");
        std::fs::write(&path, GEOJSON).unwrap();
        db.import_vector(&path, "squares").unwrap();
        Some((db, tmp))
    }

    fn sql<T>(s: &str) -> Expr<T> {
        Expr::Sql { sql: s.into() }
    }

    /// A rule filling with `fill` and stroking `width` wide.
    fn fill_rule(fill: Expr<Color>, width: Expr<f64>, filter: Option<&str>) -> Rule {
        Rule {
            name: "r".into(),
            filter: filter.map(str::to_string),
            min_scale: None,
            max_scale: None,
            symbol: Symbol {
                layers: vec![
                    SymbolLayer::Fill(FillSymbol { color: fill }),
                    SymbolLayer::Stroke(StrokeSymbol {
                        color: Color::BLACK.into(),
                        width,
                        dash: None,
                    }),
                ],
            },
        }
    }

    fn one(db: &Database, sql: &str) -> String {
        let rows = db.query_json(sql).unwrap();
        assert_eq!(rows.len(), 1, "{sql}");
        rows[0].clone()
    }

    #[test]
    fn style_macros_evaluate() {
        let Some(db) = spatial_available() else {
            return;
        };
        assert_eq!(
            one(
                &db,
                "SELECT color_ramp('viridis', 0) AS a, color_ramp('Viridis', 0.5) AS b, \
                 color_ramp('viridis', 1) AS c, color_ramp('viridis', -3) AS lo, \
                 color_ramp('viridis', 7.5) AS hi, color_ramp('viridis', 1 / 16) AS mid"
            ),
            r##"{"a":"#440154","b":"#21908c","c":"#fde725","lo":"#440154","hi":"#fde725","mid":"#461768"}"##
        );
        assert_eq!(
            one(
                &db,
                "SELECT color_ramp('magma', 0) AS m, color_ramp('blues', 1) AS b, \
                 color_ramp('greens', 0.5) AS g, color_ramp('nope', 0.5) AS unknown, \
                 color_ramp('viridis', NULL) AS null_t, color_ramp('viridis', 1::BIGINT) AS int_t"
            ),
            r##"{"m":"#000004","b":"#08306b","g":"#74c476","unknown":null,"null_t":null,"int_t":"#fde725"}"##
        );
        assert_eq!(
            one(
                &db,
                "SELECT interpolate_linear(5, 0, 0, 10, 100) AS mid, \
                 interpolate_linear(-5, 0, 10, 10, 20) AS below, \
                 interpolate_linear(50, 0, 10, 10, 20) AS above, \
                 interpolate_linear(1, 1, 3, 1, 9) AS flat, \
                 interpolate_linear(NULL, 1, 3, 2, 9) AS null_t, \
                 size_by_scale(2, 5e6, 1e7) AS zoomed_in, size_by_scale(2, 0, 1e7) AS zero"
            ),
            r#"{"mid":50.0,"below":10.0,"above":20.0,"flat":3.0,"null_t":null,"zoomed_in":4.0,"zero":2.0}"#
        );
        assert_eq!(
            one(
                &db,
                "SELECT step(4, '#ff0000', 5, '#0000ff') AS s1, step(5, 'a', 5, 'b') AS s2, \
                 step(NULL, 'a', 5, 'b') AS s3, step(4, 1, 5, 2.5) AS n1, \
                 step(6::BIGINT, 1, 5, 2.5) * 2 AS n2, step(NULL, 1, 5, 2) AS n3"
            ),
            r##"{"s1":"#ff0000","s2":"b","s3":null,"n1":1.0,"n2":5.0,"n3":null}"##
        );
    }

    #[test]
    fn styled_queries_evaluate_properties_per_feature() {
        let Some((db, _tmp)) = squares() else {
            return;
        };
        let rule = fill_rule(
            sql("color_ramp('viridis', pop / 20)"),
            sql("pop / 10 * scale_denominator / 2e7 -- points"),
            None,
        );
        let mut rows = db
            .query_styled(&compile(&rule, &SQUARES, &params("EPSG:3857")))
            .unwrap();
        rows.sort_by_key(|r| r.feature_id);
        let values: Vec<_> = rows.iter().map(|r| r.values.clone()).collect();
        let text = |s: &str| Some(SlotValue::Text(s.into()));
        assert_eq!(
            values,
            [
                vec![text("#21908c"), Some(SlotValue::Number(1.0))],
                vec![text("#fde725"), Some(SlotValue::Number(2.0))],
            ]
        );

        // The filter selects features; NULLs and non-numbers come back as None.
        let rule = fill_rule(
            sql("CASE WHEN pop > 100 THEN '#ff0000' END"),
            sql("name"),
            Some("pop > 15 AND ST_Intersects(view_bbox, ST_Point(1, 1))"),
        );
        let rows = db
            .query_styled(&compile(&rule, &SQUARES, &params("EPSG:3857")))
            .unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].values, [None, None]);
        assert_eq!(db.queries_run(), 2);
    }

    #[test]
    fn bad_style_sql_is_a_database_error_and_runs_one_statement() {
        let Some((db, _tmp)) = squares() else {
            return;
        };
        for rule in [
            fill_rule(sql("no_such_column"), 1.0.into(), None),
            fill_rule(sql("color_ramp('viridis')"), 1.0.into(), None),
            fill_rule(Color::WHITE.into(), sql("1 +"), None),
            fill_rule(sql("color_ramp('viridis', name)"), 1.0.into(), None),
            fill_rule(Color::WHITE.into(), 1.0.into(), Some("pop >")),
            // Escaping the expression to run a second statement is an error.
            fill_rule(
                Color::WHITE.into(),
                1.0.into(),
                Some("true) ; DROP TABLE squares; SELECT (1"),
            ),
            fill_rule(
                sql("'#fff') AS p0 FROM squares; DROP TABLE squares; SELECT ('#fff'"),
                1.0.into(),
                None,
            ),
        ] {
            let q = compile(&rule, &SQUARES, &params("EPSG:3857"));
            assert!(
                matches!(db.query_styled(&q), Err(DataError::Db(_))),
                "{}",
                q.sql
            );
        }
        assert_eq!(db.row_count("squares").unwrap(), 2);
        assert_eq!(db.queries_run(), 7);
    }

    #[test]
    fn copy_to_file_persists_tables() {
        let Some(db) = spatial_available() else {
            return;
        };
        db.execute_batch("CREATE TABLE t AS SELECT 1 AS x").unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("data.duckdb");
        db.copy_to_file(&path).unwrap();
        drop(db);
        let reopened = Database::open(&path).unwrap();
        assert_eq!(reopened.row_count("t").unwrap(), 1);
        assert_eq!(
            reopened.list_tables().unwrap().len(),
            1,
            "nothing but the user's tables"
        );
        drop(reopened);

        // The style macros are per connection, not stored in the file.
        let raw = Connection::open(&path).unwrap();
        let macros: i64 = raw
            .query_row(
                "SELECT count(*) FROM duckdb_functions() \
                 WHERE function_name IN ('color_ramp', 'interpolate_linear', 'step', 'size_by_scale')",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(macros, 0);
    }

    #[test]
    fn check_crs_uses_duckdbs_proj() {
        let Some(db) = spatial_available() else {
            return;
        };
        for ok in ["EPSG:8857", "ESRI:54030", "+proj=robin +lon_0=150"] {
            db.check_crs(ok).unwrap_or_else(|e| panic!("{ok}: {e}"));
        }
        // GDAL accepts these spellings; DuckDB's PROJ does not.
        for gdal_only in ["EPSGA:4326", "CRS:84", "osgb:BNG"] {
            crate::validate_crs(gdal_only).unwrap_or_else(|e| panic!("{gdal_only}: {e}"));
            let err = db.check_crs(gdal_only).unwrap_err();
            assert!(err.to_string().contains("DuckDB"), "{gdal_only}: {err}");
        }
        assert!(matches!(
            db.check_crs("EPSG:999999"),
            Err(DataError::InvalidCrs { .. })
        ));
    }
}
