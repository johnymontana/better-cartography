//! Style compilation: a [`Rule`] becomes one DuckDB query per layer and
//! render (PLAN §4.6, ADR 0003).
//!
//! Every symbol-layer property that is an
//! [`Expr::Sql`](carto_core::Expr::Sql) becomes a column of the query;
//! constants stay in Rust and cost nothing per feature. The rule's filter
//! becomes the `WHERE` clause. Expressions may use any column of the
//! layer's table, any DuckDB function, the helper macros registered by
//! [`Database`](crate::Database) (`interpolate_linear`, `step`, `color_ramp`,
//! `size_by_scale`) and two render parameters:
//!
//! - `scale_denominator` (`DOUBLE`): the map scale is 1 : `scale_denominator`
//!   at the output size;
//! - `view_bbox` (`GEOMETRY`): a rectangle covering the visible part of the
//!   map, in the layer's CRS, the CRS of its geometry column, so that
//!   `ST_Intersects(geom, view_bbox)` selects the features in view. When the
//!   map CRS differs it is the bounding box of the view mapped into the
//!   layer's CRS, padded slightly. When the view reaches beyond the map
//!   projection's valid area (a whole-world view in Equal Earth, say), it
//!   covers everything: the whole world for a geographic layer.
//!
//! Expressions see the table's own columns, so `geom` is the untransformed
//! geometry. The query returns it reprojected to the map CRS; a geographic
//! layer's geometry is first clipped to the map projection's domain and
//! split where the projection cuts the globe open (#12), and features with
//! nothing inside the domain are left out. The parameters are bound to the
//! query (`?`, [`CompiledQuery::params`]) and live in a one-row subquery
//! named [`PARAMS_ALIAS`]. If the layer has a column called
//! `scale_denominator` or `view_bbox`, the bare name is ambiguous and DuckDB
//! rejects the expression: qualify it, as `"<table>".view_bbox` for the
//! column or `__carto_params.view_bbox` for the parameter.
//!
//! Colours are hex strings (`#rrggbb` or `#rrggbbaa`), lengths numbers in
//! points, a label's text any value cast to text and its priority a number.
//! A value that cannot be used (`NULL`, a malformed colour) falls back to a
//! default for that feature; the scene builder reports it (a feature whose
//! label text is `NULL` simply gets no label).

use carto_core::{Bbox, GradientSpec, Rule, StopSpec, SymbolLayer};

use crate::db::{GEN_GEOM, geographic_info, transform_expr, transform_sql, try_clip_expr};
use crate::{quote_ident, quote_literal};

/// Alias of the one-row subquery that holds the render parameters. Imported
/// tables are named by [`sanitize_table_name`](crate::sanitize_table_name),
/// which never starts a name with an underscore, so a layer's table never
/// shares it and `<table>.<column>` in an expression always means the
/// layer's column. (DuckDB 1.5 accepts a table and a subquery with the same
/// name, resolving `name.column` by which of them has the column, so with
/// a plain `params` alias a `params` table would turn `params.view_bbox`
/// into a lookup in two places.)
pub const PARAMS_ALIAS: &str = "__carto_params";

/// Alias of a layer's [generalized copy](TableSource::generalized) in the
/// query; like [`PARAMS_ALIAS`] it cannot be an imported table's name.
pub const GEN_ALIAS: &str = "__carto_gen";

/// The properties of a symbol layer that can be SQL expressions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Property {
    FillColor,
    HatchColor,
    HatchWidth,
    HatchBackground,
    StrokeColor,
    StrokeWidth,
    KnockoutWidth,
    /// Signed: points to the left of the line.
    StrokeOffset,
    MarkerSize,
    MarkerOffset,
    MarkerFill,
    MarkerStrokeColor,
    MarkerStrokeWidth,
    /// Degrees clockwise; any finite number.
    MarkerRotation,
    SvgMarkerSize,
    SvgMarkerOffset,
    /// Degrees clockwise; any finite number.
    SvgMarkerRotation,
    SvgMarkerFill,
    SvgMarkerStroke,
    LabelText,
    LabelSize,
    LabelColor,
    LabelPriority,
    LabelHaloColor,
    LabelHaloWidth,
    /// The colour of stop `n` (from 0) of a fill's gradient.
    FillGradientStop(u8),
    /// The colour of stop `n` (from 0) of a stroke's gradient.
    StrokeGradientStop(u8),
}

impl Property {
    /// Whether the property is a colour (read as a hex string) rather than a
    /// length (read as a number of points).
    pub fn is_color(self) -> bool {
        matches!(
            self,
            Property::HatchColor
                | Property::HatchBackground
                | Property::FillColor
                | Property::StrokeColor
                | Property::MarkerFill
                | Property::MarkerStrokeColor
                | Property::SvgMarkerFill
                | Property::SvgMarkerStroke
                | Property::LabelColor
                | Property::LabelHaloColor
                | Property::FillGradientStop(_)
                | Property::StrokeGradientStop(_)
        )
    }

    /// Whether the property is read as text (`VARCHAR`): a colour or a
    /// label's text. Anything else is a number (`DOUBLE`).
    pub fn is_text(self) -> bool {
        self.is_color() || self == Property::LabelText
    }

    /// How warnings name the property, e.g. `fill color`, or `fill gradient
    /// stop 2 color` for the second stop.
    pub fn label(self) -> String {
        let label = match self {
            Property::FillColor => "fill color",
            Property::HatchColor => "hatch color",
            Property::HatchWidth => "hatch width",
            Property::HatchBackground => "hatch background",
            Property::StrokeColor => "stroke color",
            Property::StrokeWidth => "stroke width",
            Property::KnockoutWidth => "knockout width",
            Property::StrokeOffset => "stroke offset",
            Property::MarkerSize => "marker size",
            Property::MarkerOffset => "marker offset",
            Property::MarkerFill => "marker fill",
            Property::MarkerStrokeColor => "marker stroke color",
            Property::MarkerStrokeWidth => "marker stroke width",
            Property::MarkerRotation => "marker rotation",
            Property::SvgMarkerSize => "SVG marker size",
            Property::SvgMarkerOffset => "SVG marker offset",
            Property::SvgMarkerRotation => "SVG marker rotation",
            Property::SvgMarkerFill => "SVG marker fill",
            Property::SvgMarkerStroke => "SVG marker stroke",
            Property::LabelText => "label text",
            Property::LabelSize => "label size",
            Property::LabelColor => "label color",
            Property::LabelPriority => "label priority",
            Property::LabelHaloColor => "label halo color",
            Property::LabelHaloWidth => "label halo width",
            Property::FillGradientStop(n) => {
                return format!("fill gradient stop {} color", u16::from(n) + 1);
            }
            Property::StrokeGradientStop(n) => {
                return format!("stroke gradient stop {} color", u16::from(n) + 1);
            }
        };
        label.to_string()
    }
}

/// One SQL-valued property: a column of the compiled query.
#[derive(Debug, Clone, PartialEq)]
pub struct Slot {
    /// Index of the symbol layer in [`Symbol::layers`](carto_core::Symbol::layers).
    pub layer: usize,
    pub property: Property,
    /// The style's expression, as written.
    pub sql: String,
}

/// A style-compiled query. Its columns are `rowid`, the reprojected geometry
/// as GeoJSON, then one column per [`Slot`] in order.
#[derive(Debug, Clone, PartialEq)]
pub struct CompiledQuery {
    /// For a layer clipped to the map projection's domain, the start of a
    /// query for the `rowid` and geometry of the features whose clip failed
    /// in [`sql`](Self::sql) (`NULL` geometry; see [`ClipRepair`]), clipped
    /// once made valid: it ends with `rowid IN `, and the feature ids in
    /// parentheses complete it.
    pub repair_sql: Option<String>,
    /// The `SELECT`, which [`Database::query_styled`](crate::Database::query_styled)
    /// prepares as one statement and runs with [`params`](Self::params)
    /// bound.
    pub sql: String,
    /// The value of each `?` in [`sql`](Self::sql), in order: the render
    /// parameters, `None` (bound as `NULL`) for a value that is not finite.
    /// Style SQL may add none: a placeholder in an expression (`?`, `$1`,
    /// `$name`) is refused before the query is prepared (#187).
    pub params: Vec<Option<f64>>,
    pub slots: Vec<Slot>,
    /// The tables [`sql`](Self::sql) reads: the source table and its
    /// generalized copy. Style SQL that reads any other table, a file or a
    /// table function outside the guard's list is refused before the
    /// query is prepared (#322, `one_select`).
    pub tables: Vec<String>,
}

/// A trusted, already quoted geometry SQL expression. Never serialize or
/// hash an arbitrarily larger, non-planar or collection replacement merely
/// to decide whether it can match an accepted editable path.
pub fn editable_geometry_condition(g: &str) -> String {
    let max = carto_core::feature_override::MAX_REPRESENTATION_VERTICES;
    format!(
        "ST_NPoints({g}) BETWEEN 1 AND {max} AND ST_ZMFlag({g}) = 0 AND ST_GeometryType({g}) != 'GEOMETRYCOLLECTION'"
    )
}

pub fn editable_geometry_hash(g: &str) -> String {
    format!(
        "CASE WHEN {} THEN sha256(ST_AsWKB({g})) END",
        editable_geometry_condition(g)
    )
}

/// Trusted source-CRS coordinates for a bounded second draw query. Normal
/// rows keep the original R-tree and scale-generalization plan. The stored
/// base hash is checked even when a database was changed outside refresh.
pub struct RepresentationQuery {
    row_ids: Vec<i64>,
    join: String,
    geometry: String,
}

impl RepresentationQuery {
    /// The visible source rows replaced by the edited row query. Filtering a
    /// virtual rowid beside the indexed spatial window trips DuckDB 1.5's
    /// R-tree optimizer, so discard these after the normal indexed scan.
    pub fn replaces(&self, row_id: i64) -> bool {
        self.row_ids.binary_search(&row_id).is_ok()
    }

    pub fn for_table<'a>(
        db: &crate::Database,
        source: &TableSource,
        paths: impl Iterator<Item = (i64, &'a carto_core::feature_override::GeometryOverride)>,
    ) -> Result<Option<Self>, crate::DataError> {
        let mut paths: Vec<_> = paths
            .filter(|(_, path)| path.crs.to_auth_string() == source.crs)
            .collect();
        paths.sort_by_key(|(id, _)| *id);
        if paths.is_empty() {
            return Ok(None);
        }
        if db.export_row_limit_enabled() {
            let vertices = paths.iter().map(|(_, g)| g.path.vertex_count()).sum();
            db.admit_representation_sql(vertices, paths.len())?;
        }
        let table = quote_ident(source.table);
        let column = format!("{table}.{}", quote_ident(source.geometry_column));
        let mut rows = Vec::with_capacity(paths.len());
        let mut ids = Vec::with_capacity(paths.len());
        for (id, path) in paths {
            ids.push(id);
            let json = serde_json::to_string(&path.path).expect("validated finite coordinates");
            rows.push(format!(
                "({id},{},{})",
                crate::quote_literal(&path.base_hash),
                crate::quote_literal(&json)
            ));
        }
        // Unique internal names keep ordinary style columns (including geom,
        // id and rowid) bound to the original source table.
        let columns = db.describe(source.table)?;
        let free = |base: &str| {
            let mut name = base.to_owned();
            while name.eq_ignore_ascii_case(source.table)
                || columns.iter().any(|c| c.name.eq_ignore_ascii_case(&name))
            {
                name.push('_');
            }
            name
        };
        let alias = free("__carto_repr");
        let row = free("__repr_row");
        let hash = free("__repr_hash");
        let path = free("__repr_path");
        let digest = editable_geometry_hash(&column);
        Ok(Some(Self {
            row_ids: ids,
            join: format!(
                " JOIN (VALUES {}) AS {alias}({row},{hash},{path}) ON {table}.rowid = {alias}.{row}",
                rows.join(",")
            ),
            geometry: format!(
                "CASE WHEN {digest} = {alias}.{hash} THEN ST_GeomFromGeoJSON({alias}.{path}) ELSE {column} END"
            ),
        }))
    }
}

/// The table a vector layer reads.
#[derive(Debug, Clone, Copy)]
pub struct TableSource<'a> {
    pub table: &'a str,
    pub geometry_column: &'a str,
    /// CRS of the geometry column, e.g. `EPSG:4326`.
    pub crs: &'a str,
    /// The table's [generalized copy](crate::Database::generalized_source)
    /// for the render's scale (#11), whose geometry the query reads instead
    /// of the table's, joined by feature id; `None` reads the table's own.
    /// Either way the query's feature ids are the table's `rowid`s and every
    /// style expression and filter sees the table's columns, `geom` and
    /// `rowid` included.
    pub generalized: Option<&'a str>,
    /// Trusted engine selection (e.g. tile zoom and source layer), applied
    /// in addition to the style's filter. Never populated from style SQL.
    pub extra_where: Option<&'a str>,
    /// A stable id column for tile caches; imported tables use `rowid`.
    pub feature_id_column: Option<&'a str>,
    /// Web Mercator tiles have buffered coordinates and sparse straight
    /// edges. Prepare those edges before projecting into a different CRS.
    pub tile_geometry: bool,
}

/// What a render binds into every expression.
#[derive(Debug, Clone, Copy)]
pub struct RenderParams<'a> {
    /// The map CRS the geometry is projected into.
    pub target_crs: &'a str,
    pub scale_denominator: f64,
    /// The visible extent in `target_crs` units. Expressions see it in the
    /// layer's CRS as `view_bbox` (see the [module docs](self)).
    pub view_bbox: Bbox,
    /// The part of the layer to read, in the layer's CRS (see
    /// [`layer_window`](crate::layer_window)): only features that intersect
    /// it are queried, through the table's R-tree index. `None` reads the
    /// whole table.
    pub window: Option<Bbox>,
}

/// A value read from a slot column.
#[derive(Debug, Clone, PartialEq)]
pub enum SlotValue {
    Text(String),
    Number(f64),
}

/// One feature of a [`CompiledQuery`]'s result.
#[derive(Debug, Clone, PartialEq)]
pub struct StyledRow {
    pub feature_id: i64,
    /// The geometry in the map CRS, as GeoJSON.
    pub geojson: String,
    /// One value per [`Slot`], `None` where the expression gave `NULL` (or,
    /// for a length, something that is not a number).
    pub values: Vec<Option<SlotValue>>,
    /// How clipping to the map projection's domain went for this feature.
    pub repair: ClipRepair,
}

/// How a feature of a clipped layer got through the clip (#178). GEOS
/// cannot overlay some invalid geometries (a `TopologyException`); rather
/// than fail the whole query, such a feature is clipped once made valid
/// (`ST_MakeValid`), or, if that fails too, comes back without a geometry
/// so the scene builder can count it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ClipRepair {
    /// Clipped as it is, or not clipped at all.
    #[default]
    None,
    /// Clipped once made valid.
    Repaired,
    /// Not clipped even once made valid: it has no geometry
    /// ([`StyledRow::geojson`] is empty) and is not drawn.
    Skipped,
}

/// A gradient's stops with their indices, at most
/// [`GradientSpec::MAX_STOPS`] (validation refuses more): the index is a
/// `u8` in a [`Property`].
fn gradient_stops(gradient: Option<&GradientSpec>) -> impl Iterator<Item = (u8, &StopSpec)> {
    gradient
        .into_iter()
        .flat_map(|g| g.stops.iter().take(GradientSpec::MAX_STOPS))
        .zip(0u8..)
        .map(|(stop, n)| (n, stop))
}

/// Compile `rule` against `source` into a single query.
///
/// This is pure string building, so the SQL can be asserted in tests. The
/// render parameters are bound (PLAN §4.6): each is a `?` in a one-row
/// [`PARAMS_ALIAS`] subquery, with its value in [`CompiledQuery::params`],
/// so expressions refer to them by name and a rule's SQL does not change
/// with the scale or the view (only a [window](RenderParams::window) is
/// written in as literals, which the R-tree index needs).
///
/// Style SQL is pasted into the query as written, so it could end the
/// statement and start another (`true) ; DROP TABLE t; SELECT (1`).
/// [`Database::query_styled`](crate::Database::query_styled) therefore runs
/// the query only once DuckDB's parser, through `json_serialize_sql`, has
/// found it to be exactly one `SELECT`; anything else is an error and
/// nothing runs. The whole query is checked, not each expression, because
/// an expression can open a quote or a comment that a later part of the
/// query closes. This guard replaces running the query inside DuckDB's
/// `query()` table function, which also allowed only one statement but
/// cannot see bound parameters. Preparing the query is no check:
/// `duckdb::Connection::prepare` runs every statement but the last of a
/// string that holds several. DuckDB still evaluates each rule as one
/// `SELECT` (PLAN §4.2).
///
/// Scale ranges (`min_scale`, `max_scale`) are not applied here. With a
/// [`window`](RenderParams::window) only the features that intersect it are
/// read, through the table's R-tree index.
///
/// With a [generalized copy](TableSource::generalized) the table is joined
/// to it by feature id (`<table> JOIN "<copy>" AS __carto_gen USING
/// (rowid)`, so that a bare `rowid` in style SQL is not ambiguous) and the
/// copy's geometry is what is clipped and projected; the feature ids, the
/// filter and every expression still refer to the table. A window is
/// tested against both geometries, each through its own table's R-tree
/// index: DuckDB then joins two small sets of rows rather than probing the
/// whole table with the copy's, which costs a scan of every column the
/// rule reads, however small the window. Without a copy the SQL is that of
/// a table alone.
pub fn compile(rule: &Rule, source: &TableSource, params: &RenderParams) -> CompiledQuery {
    compile_representation(rule, source, params, None)
}

/// The second, bounded row query for edited features replaces only the draw
/// geometry. The rule's SQL expressions still read the original table columns.
pub fn compile_representation(
    rule: &Rule,
    source: &TableSource,
    params: &RenderParams,
    edits: Option<&RepresentationQuery>,
) -> CompiledQuery {
    let mut slots = Vec::new();
    let mut add = |layer: usize, property: Property, sql: Option<&str>| {
        if let Some(sql) = sql {
            slots.push(Slot {
                layer,
                property,
                sql: sql.to_string(),
            });
        }
    };
    for (i, layer) in rule.symbol.layers.iter().enumerate() {
        match layer {
            SymbolLayer::Fill(f) => {
                add(i, Property::FillColor, f.color.sql());
                for (n, stop) in gradient_stops(f.gradient.as_ref()) {
                    add(i, Property::FillGradientStop(n), stop.color.sql());
                }
            }
            SymbolLayer::Hatch(h) => {
                add(i, Property::HatchColor, h.color.sql());
                add(i, Property::HatchWidth, h.width.sql());
                add(
                    i,
                    Property::HatchBackground,
                    h.background.as_ref().and_then(|e| e.sql()),
                );
            }
            SymbolLayer::Pattern(_) => {}
            SymbolLayer::Knockout(k) => add(i, Property::KnockoutWidth, k.width_pt.sql()),
            SymbolLayer::Stroke(s) => {
                add(i, Property::StrokeColor, s.color.sql());
                add(i, Property::StrokeWidth, s.width.sql());
                for (n, stop) in gradient_stops(s.gradient.as_ref()) {
                    add(i, Property::StrokeGradientStop(n), stop.color.sql());
                }
                add(i, Property::StrokeOffset, s.offset.sql());
            }
            SymbolLayer::Marker(m) => {
                add(i, Property::MarkerSize, m.size.sql());
                add(i, Property::MarkerOffset, m.offset.sql());
                add(i, Property::MarkerFill, m.fill.sql());
                if let Some(s) = &m.stroke {
                    add(i, Property::MarkerStrokeColor, s.color.sql());
                    add(i, Property::MarkerStrokeWidth, s.width.sql());
                }
                add(i, Property::MarkerRotation, m.rotation.sql());
            }
            SymbolLayer::SvgMarker(m) => {
                add(i, Property::SvgMarkerSize, m.size.sql());
                add(i, Property::SvgMarkerOffset, m.offset.sql());
                add(i, Property::SvgMarkerRotation, m.rotation.sql());
                add(
                    i,
                    Property::SvgMarkerFill,
                    m.fill.as_ref().and_then(|e| e.sql()),
                );
                add(
                    i,
                    Property::SvgMarkerStroke,
                    m.stroke.as_ref().and_then(|e| e.sql()),
                );
            }
            SymbolLayer::Label(l) => {
                add(i, Property::LabelText, l.text.sql());
                add(i, Property::LabelSize, l.size.sql());
                add(i, Property::LabelColor, l.color.sql());
                add(i, Property::LabelPriority, l.priority.sql());
                if let Some(halo) = &l.halo {
                    add(i, Property::LabelHaloColor, halo.color.sql());
                    add(i, Property::LabelHaloWidth, halo.width.sql());
                }
            }
        }
    }

    let t = quote_ident(source.table);
    let fid = source
        .feature_id_column
        .map(quote_ident)
        .unwrap_or_else(|| "rowid".into());
    // The table, joined to its generalized copy if it has one, and the
    // geometry the query reads.
    let table_geom = format!("{t}.{}", quote_ident(source.geometry_column));
    let (mut from, g) = match source.generalized {
        // Not a subquery that leaves out the copy's `rowid`: DuckDB then
        // reads the copy without its R-tree index.
        Some(generalized) => (
            format!(
                "{t} JOIN {} AS {GEN_ALIAS} USING (rowid)",
                quote_ident(generalized)
            ),
            format!("{GEN_ALIAS}.{GEN_GEOM}"),
        ),
        None => (t.clone(), table_geom.clone()),
    };
    if let Some(plan) = edits {
        from.push_str(&plan.join);
    }
    let g = edits.map_or(g, |plan| plan.geometry.clone());
    // Clipped without the repair, which a second query makes for the
    // features it fails for (#178; `Database::query_styled`).
    let (projection_geometry, projection_crs) =
        if source.tile_geometry && source.crs != params.target_crs {
            (tile_projection_geometry(&g), "EPSG:4326")
        } else {
            (g.clone(), source.crs)
        };
    let clipped = try_clip_expr(&projection_geometry, projection_crs, params.target_crs);
    let geom = transform_sql(
        clipped.as_deref().unwrap_or(&projection_geometry),
        projection_crs,
        params.target_crs,
    );
    let mut sql = format!("SELECT {t}.{fid}, ST_AsGeoJSON({geom}) AS geom");
    for (i, slot) in slots.iter().enumerate() {
        // The newline ends a trailing `--` comment in the expression before
        // the closing parenthesis.
        let column = if slot.property.is_text() {
            format!("CAST(({}\n) AS VARCHAR)", slot.sql)
        } else {
            format!("TRY_CAST(({}\n) AS DOUBLE)", slot.sql)
        };
        sql.push_str(&format!(",\n  {column} AS p{i}"));
    }
    // The window as literals, not as a column of the parameters: DuckDB
    // answers `ST_Intersects` of an indexed column and a constant rectangle
    // from the R-tree index. It also leaves out `NULL` geometries, and has
    // to: with an `IS NOT NULL` on the column as well, DuckDB scans the
    // whole table.
    //
    // With a generalized copy both the copy's geometry and the table's are
    // tested, each from its own index. A feature only one of them meets
    // the window with is within the tolerance, under 0.3 pt, of its edge.
    let selection = match params.window {
        Some(w) => {
            let d = double_literal;
            let window = format!(
                "ST_MakeEnvelope({}, {}, {}, {})",
                d(w.min_x),
                d(w.min_y),
                d(w.max_x),
                d(w.max_y)
            );
            match source.generalized {
                Some(_) => format!(
                    "ST_Intersects({g}, {window}) AND ST_Intersects({table_geom}, {window})"
                ),
                None => format!("ST_Intersects({g}, {window})"),
            }
        }
        None => format!("{g} IS NOT NULL"),
    };
    // The parameters' values, in the order of their `?`s.
    let mut values = vec![bound(params.scale_denominator)];
    let view_bbox = view_bbox_sql(params.view_bbox, source.crs, params.target_crs, &mut values);
    sql.push_str(&format!(
        "\nFROM {from}, (SELECT CAST(? AS DOUBLE) AS scale_denominator, {view_bbox} AS view_bbox) \
         AS {PARAMS_ALIAS}\nWHERE {selection}"
    ));
    // A feature wholly outside the map projection's domain clips to an
    // empty geometry, which has nothing to draw. With a window the test
    // also refers to the parameters (`view_bbox` is never NULL, so this
    // changes no result): a second test of the geometry column alone would
    // be pushed into the table scan beside the window, and DuckDB 1.5 then
    // scans the whole table instead of the index. A feature the clip fails
    // for is `NULL` and stays, without a geometry, to be repaired (#178).
    if let Some(clipped) = &clipped {
        let kept = format!("NOT coalesce(ST_IsEmpty({clipped}), false)");
        if params.window.is_some() {
            sql.push_str(&format!(
                " AND ({kept} OR {PARAMS_ALIAS}.view_bbox IS NULL)"
            ));
        } else {
            sql.push_str(&format!(" AND {kept}"));
        }
    }
    if let Some(selection) = source.extra_where {
        sql.push_str(&format!(" AND ({selection})"));
    }
    if let Some(filter) = rule.filter.as_deref().filter(|f| !f.trim().is_empty()) {
        sql.push_str(&format!(" AND ({filter}\n)"));
    }
    let repair_sql = clipped.is_some().then(|| {
        let geom = transform_expr(&projection_geometry, projection_crs, params.target_crs);
        match source.generalized {
            Some(generalized) => format!(
                "SELECT {GEN_ALIAS}.rowid, ST_AsGeoJSON({geom}) FROM {} AS {GEN_ALIAS} \
                 WHERE {GEN_ALIAS}.rowid IN ",
                quote_ident(generalized)
            ),
            None => {
                format!("SELECT {t}.{fid}, ST_AsGeoJSON({geom}) FROM {from} WHERE {t}.{fid} IN ")
            }
        }
    });
    CompiledQuery {
        repair_sql,
        sql,
        params: values,
        slots,
        tables: std::iter::once(source.table)
            .chain(source.generalized)
            .map(str::to_string)
            .collect(),
    }
}

/// Decoded tile geometry has been clipped to the Mercator world and
/// densified. Bring it into geographic coordinates so the existing domain
/// clip can split it at the target projection's cuts before transforming.
fn tile_projection_geometry(g: &str) -> String {
    transform_sql(g, "EPSG:3857", "EPSG:4326")
}

/// Grid segments per side when mapping the view into the layer's CRS.
const VIEW_GRID: u32 = 16;

/// The `view_bbox` parameter: `view` (in `target_crs`) as a rectangle in
/// `source_crs`, the layer's CRS (see the [module docs](self)). What
/// depends on the view is bound: the value of each `?` in the SQL is added
/// to `params`, in order.
///
/// With one CRS this is the view itself. Otherwise a 17 × 17 grid over the
/// view is mapped into the layer's CRS, and the rectangle is the samples'
/// bounding box, padded by 1/32 of its size on each side for the curvature
/// between samples. Each sample is projected back and must land where it
/// started: outside a projection's valid area PROJ returns plausible but
/// wrong coordinates rather than an error (inverse Equal Earth maps
/// `(-2e7, 9e6)`, beyond the edge of the world, to about 7.6° E 89.99° N).
/// If any sample fails that check the view shows the edge of the map
/// projection and the rectangle covers everything. For a geographic layer
/// it is also clamped to the world, and it reaches a pole and all
/// longitudes when that pole is in view (as in a polar stereographic map,
/// where no sample need land on the pole itself). The rectangle is in
/// longitudes east of the layer's own prime meridian, which DuckDB's PROJ
/// applies (#121). On another meridian than Greenwich the layer's data may
/// lie past its own ±180° (PROJ writes Greenwich's −180..180 as
/// −182.34..177.66 east of Paris), so the world it is clamped to, and the
/// longitudes a pole in view reaches, are widened by the meridian's offset
/// on both sides (`world_lon_reach`, #136), as the query window's are. A
/// Greenwich-based layer's world is −180..180, as before. A layer in grads
/// (NTF (Paris) as EPSG:4807) has the same world in its own unit, its poles
/// at ±100 grads (#132).
fn view_bbox_sql(
    view: Bbox,
    source_crs: &str,
    target_crs: &str,
    params: &mut Vec<Option<f64>>,
) -> String {
    let d = double_literal;
    let corners = [view.min_x, view.min_y, view.max_x, view.max_y].map(bound);
    if source_crs == target_crs {
        params.extend(corners);
        return "ST_MakeEnvelope(?, ?, ?, ?)".to_string();
    }
    let (src, tgt) = (quote_literal(source_crs), quote_literal(target_crs));
    let n = VIEW_GRID;
    let (dx, dy) = (view.width() / n as f64, view.height() / n as f64);
    // How far a sample may move on the way back, in map units: the error of
    // iterative inverses (Equal Earth, Robinson), not a different place.
    let tolerance = view.width().max(view.height()) * 1e-3;
    let source = geographic_info(source_crs);
    let geographic = source.geographic;
    let (reach, pole) = source.world();
    // Everything: the world for a geographic layer, else a rectangle far
    // larger than any projected CRS's extent but small enough that
    // intersection tests stay exact in doubles.
    let (lo_x, lo_y, hi_x, hi_y) = if geographic {
        (-reach, -pole, reach, pole)
    } else {
        (-1e12, -1e12, 1e12, 1e12)
    };
    let everything = format!(
        "ST_MakeEnvelope({}, {}, {}, {})",
        d(lo_x),
        d(lo_y),
        d(hi_x),
        d(hi_y)
    );
    // A pole in view adds its latitude at both ends of the longitude range.
    let poles = if geographic {
        format!(
            "\n      UNION ALL SELECT x, lat, true FROM (VALUES ({ly1}), ({ly0})) AS p(lat), \
             (VALUES ({lx0}), ({lx1})) AS q(x) \
             WHERE ST_Intersects(ST_MakeEnvelope(?, ?, ?, ?), \
             ST_Transform(ST_Point(0, lat), {src}, {tgt}, true))",
            lx0 = d(lo_x),
            lx1 = d(hi_x),
            ly0 = d(lo_y),
            ly1 = d(hi_y),
        )
    } else {
        String::new()
    };
    // The values of the `?`s below, in order: the tolerance (twice), the
    // grid's origin and steps, then the view's corners for the poles.
    // Each has a type DuckDB can tell without its value (the grid's are
    // cast, as `+` has many): with one it cannot, DuckDB defers binding the
    // whole query until it runs, and preparing it would no longer find an
    // unknown column (`Database::check_style_sql`).
    params.extend([tolerance, tolerance, view.min_x, dx, view.min_y, dy].map(bound));
    if geographic {
        params.extend(corners);
    }
    format!(
        "(SELECT CASE WHEN bool_and(ok) THEN ST_MakeEnvelope(\
         \n      greatest(min(x) - (max(x) - min(x)) / 32, {lx0}), greatest(min(y) - (max(y) - min(y)) / 32, {ly0}),\
         \n      least(max(x) + (max(x) - min(x)) / 32, {lx1}), least(max(y) + (max(y) - min(y)) / 32, {ly1}))\
         \n    ELSE {everything} END\
         \n  FROM (SELECT ST_X(s) AS x, ST_Y(s) AS y, coalesce(isfinite(ST_X(s)) AND isfinite(ST_Y(s)) \
         AND abs(ST_X(b) - mx) <= ? AND abs(ST_Y(b) - my) <= ?, false) AS ok\
         \n    FROM (SELECT mx, my, s, ST_Transform(s, {src}, {tgt}, true) AS b\
         \n      FROM (SELECT mx, my, ST_Transform(ST_Point(mx, my), {tgt}, {src}, true) AS s\
         \n        FROM (SELECT CAST(? AS DOUBLE) + i * CAST(? AS DOUBLE) AS mx, \
         CAST(? AS DOUBLE) + j * CAST(? AS DOUBLE) AS my \
         FROM range(0, {samples}) AS gi(i), range(0, {samples}) AS gj(j))))\
         {poles}))",
        lx0 = d(lo_x),
        ly0 = d(lo_y),
        lx1 = d(hi_x),
        ly1 = d(hi_y),
        samples = n + 1,
    )
}

/// A render parameter's value: `None`, bound as `NULL`, when it is not
/// finite.
fn bound(v: f64) -> Option<f64> {
    v.is_finite().then_some(v)
}

/// A `DOUBLE` literal: scientific notation, which DuckDB reads as `DOUBLE`
/// (a plain `0.5` would be a `DECIMAL`), for the constants of a query and
/// its [window](RenderParams::window). Non-finite values become `NULL`.
fn double_literal(v: f64) -> String {
    if v.is_finite() {
        format!("{v:e}")
    } else {
        "CAST(NULL AS DOUBLE)".to_string()
    }
}

/// The render parameters an expression may name, as the one-row
/// [`PARAMS_ALIAS`] subquery of [`compile`] calls its columns (see the
/// [module docs](self)).
pub const RENDER_PARAMETERS: [&str; 2] = ["scale_denominator", "view_bbox"];

/// The names style SQL may use besides the layer's columns and DuckDB's own
/// functions: the public helper macros [`helper_macros_sql`] creates (those
/// whose names do not start with `__`, which are its internals), in the
/// order it creates them, then the [render parameters](RENDER_PARAMETERS).
/// For an editor's completion list; derived from the SQL, so a new macro is
/// listed without being named twice.
pub fn helper_names() -> &'static [&'static str] {
    static NAMES: std::sync::OnceLock<Vec<&'static str>> = std::sync::OnceLock::new();
    NAMES.get_or_init(|| {
        let mut names: Vec<&'static str> = Vec::new();
        for statement in helper_macros_sql() {
            if let Some(name) = macro_name(&statement)
                && !name.starts_with("__")
                && !names.contains(&name)
            {
                // Once per process: the list lives as long as the program.
                names.push(Box::leak(name.to_string().into_boxed_str()));
            }
        }
        names.extend(RENDER_PARAMETERS);
        names
    })
}

/// The name of the macro a `CREATE … MACRO name(…)` statement of
/// [`helper_macros_sql`] creates.
pub(crate) fn macro_name(statement: &str) -> Option<&str> {
    statement
        .split_once("MACRO ")
        .and_then(|(_, rest)| rest.split_once('('))
        .map(|(name, _)| name.trim())
}

/// A rule that carries only `filter` and, in `property`, one SQL
/// expression in the symbol layer that property belongs to, every other
/// property a constant: what [`compile`] makes of it is the query a style
/// with that filter or expression would run, with one SQL column at most.
/// [`Database::check_style_sql`](crate::Database::check_style_sql) checks
/// an expression this way before it is in a style.
pub fn probe_rule(filter: Option<&str>, property: Option<(Property, &str)>) -> Rule {
    use carto_core::{
        Color, Expr, FillSymbol, GradientShape, LabelHalo, LabelSymbol, MarkerShape, MarkerSymbol,
        StrokeSymbol, SvgMarkerSymbol, Symbol,
    };
    let layers = match property {
        None => Vec::new(),
        Some((property, text)) => {
            fn sql<T>(text: &str) -> Expr<T> {
                Expr::Sql {
                    sql: text.to_string(),
                }
            }
            let stroke = |color, width| StrokeSymbol {
                color,
                width,
                ..Default::default()
            };
            let marker = |size, fill, stroke| MarkerSymbol {
                stroke,
                ..MarkerSymbol::new(MarkerShape::Circle, size, fill)
            };
            let label = |f: &dyn Fn(&mut LabelSymbol)| {
                let mut label = LabelSymbol::new(Expr::Constant("label".into()));
                f(&mut label);
                SymbolLayer::Label(label)
            };
            let black = || Expr::Constant(Color::BLACK);
            let one = || Expr::Constant(1.0);
            // A gradient whose stop `n` is the expression, and the others
            // (at least two in all) black.
            let gradient = |n: u8| {
                let stops = (0..=n.max(1))
                    .map(|i| StopSpec {
                        offset: f64::from(i) / f64::from(n.max(1)),
                        color: if i == n { sql(text) } else { black() },
                    })
                    .collect();
                Some(GradientSpec {
                    kind: GradientShape::Radial,
                    stops,
                })
            };
            // Every property, so that a new one has to be placed here.
            let layer = match property {
                Property::FillColor => SymbolLayer::Fill(FillSymbol {
                    color: sql(text),
                    gradient: None,
                }),
                Property::HatchColor | Property::HatchWidth | Property::HatchBackground => {
                    SymbolLayer::Hatch(carto_core::HatchSymbol {
                        color: if property == Property::HatchColor {
                            sql(text)
                        } else {
                            black()
                        },
                        width: if property == Property::HatchWidth {
                            sql(text)
                        } else {
                            one()
                        },
                        background: (property == Property::HatchBackground).then(|| sql(text)),
                        spacing: 4.0,
                        angle_deg: 45.0,
                        cross: false,
                    })
                }
                Property::StrokeColor => SymbolLayer::Stroke(stroke(sql(text), one())),
                Property::StrokeWidth => SymbolLayer::Stroke(stroke(black(), sql(text))),
                Property::KnockoutWidth => {
                    SymbolLayer::Knockout(carto_core::style::KnockoutSymbol {
                        width_pt: sql(text),
                        feather_pt: 0.0,
                    })
                }
                Property::StrokeOffset => SymbolLayer::Stroke(StrokeSymbol {
                    offset: sql(text),
                    ..Default::default()
                }),
                Property::MarkerOffset => SymbolLayer::Marker(MarkerSymbol {
                    offset: sql(text),
                    ..marker(one(), black(), None)
                }),
                Property::SvgMarkerOffset => SymbolLayer::SvgMarker(SvgMarkerSymbol {
                    offset: sql(text),
                    ..SvgMarkerSymbol::new("probe.svg", one())
                }),
                Property::MarkerSize => SymbolLayer::Marker(marker(sql(text), black(), None)),
                Property::MarkerFill => SymbolLayer::Marker(marker(one(), sql(text), None)),
                Property::MarkerStrokeColor => {
                    SymbolLayer::Marker(marker(one(), black(), Some(stroke(sql(text), one()))))
                }
                Property::MarkerStrokeWidth => {
                    SymbolLayer::Marker(marker(one(), black(), Some(stroke(black(), sql(text)))))
                }
                Property::MarkerRotation => SymbolLayer::Marker(MarkerSymbol {
                    rotation: sql(text),
                    ..marker(one(), black(), None)
                }),
                Property::SvgMarkerSize => {
                    SymbolLayer::SvgMarker(SvgMarkerSymbol::new("probe.svg", sql(text)))
                }
                Property::SvgMarkerRotation => SymbolLayer::SvgMarker(SvgMarkerSymbol {
                    rotation: sql(text),
                    ..SvgMarkerSymbol::new("probe.svg", one())
                }),
                Property::SvgMarkerFill => SymbolLayer::SvgMarker(SvgMarkerSymbol {
                    fill: Some(sql(text)),
                    ..SvgMarkerSymbol::new("probe.svg", one())
                }),
                Property::SvgMarkerStroke => SymbolLayer::SvgMarker(SvgMarkerSymbol {
                    stroke: Some(sql(text)),
                    ..SvgMarkerSymbol::new("probe.svg", one())
                }),
                Property::LabelText => SymbolLayer::Label(LabelSymbol::new(sql(text))),
                Property::LabelSize => label(&|l| l.size = sql(text)),
                Property::LabelColor => label(&|l| l.color = sql(text)),
                Property::LabelPriority => label(&|l| l.priority = sql(text)),
                Property::LabelHaloColor => label(&|l| {
                    l.halo = Some(LabelHalo {
                        color: sql(text),
                        width: one(),
                    })
                }),
                Property::LabelHaloWidth => label(&|l| {
                    l.halo = Some(LabelHalo {
                        color: black(),
                        width: sql(text),
                    })
                }),
                Property::FillGradientStop(n) => SymbolLayer::Fill(FillSymbol {
                    color: black(),
                    gradient: gradient(n),
                }),
                Property::StrokeGradientStop(n) => SymbolLayer::Stroke(StrokeSymbol {
                    gradient: gradient(n),
                    ..stroke(black(), one())
                }),
            };
            vec![layer]
        }
    };
    Rule {
        name: "check".into(),
        filter: filter.map(str::to_string),
        min_scale: None,
        max_scale: None,
        symbol: Symbol { layers },
    }
}

/// The helper macros, one `CREATE` statement each. They are `TEMP` macros:
/// they live in the connection, not in the project database, so they are
/// never saved into a package and every connection gets the current
/// definitions.
///
/// - `interpolate_linear(t, t0, v0, t1, v1)`: `v0` at `t0` to `v1` at `t1`,
///   clamped outside that range.
/// - `step(t, v0, t1, v1)`: `v0` below `t1`, `v1` from `t1` on, for numbers
///   or strings (colours); `NULL` when `t` is.
/// - `size_by_scale(base, scale, reference_scale)`: `base` at the reference
///   scale denominator, growing as the map zooms in (`base * reference_scale
///   / scale`), e.g. `size_by_scale(4, scale_denominator, 5e7)`.
/// - `color_ramp(name, t)`: a hex colour from a named ramp of the [style
///   library](carto_core::library::ramps) (any number of evenly spaced
///   stops, name matched ignoring case) at `t` in 0..1 (clamped),
///   interpolated per channel between neighbouring stops; `NULL` for an
///   unknown name or a `NULL` `t`.
///
/// Numeric parameters are `DOUBLE`, so integer and decimal arguments convert
/// implicitly while text needs an explicit cast. The parameters are typed
/// (DuckDB 1.4+, allowed for `TEMP` macros) rather than untyped because
/// DuckDB checks an untyped macro body by binding it and catching the
/// "parameter not resolved" exception, a catch that missed in the binaries
/// that link Skia until #95 was fixed; typed parameters need no catch and
/// stay as defence in depth. `least` and `greatest` skip `NULL`s, so
/// `__carto_clamp01` passes `NULL` through explicitly: a missing value must
/// not clamp to an end.
pub(crate) fn helper_macros_sql() -> Vec<String> {
    let mut ramps = String::from("CASE lower(name)");
    for ramp in carto_core::library::ramps() {
        let lists: Vec<String> = ramp
            .stops
            .iter()
            .map(|c| format!("[{}, {}, {}]", c.r, c.g, c.b))
            .collect();
        ramps.push_str(&format!(
            " WHEN {} THEN [{}]",
            quote_literal(&ramp.name.to_lowercase()),
            lists.join(", ")
        ));
    }
    ramps.push_str(" ELSE CAST(NULL AS INTEGER[][]) END");
    // A ramp of n stops (`r`, a list of [r, g, b]) has n - 1 segments; `x`
    // runs over 0..n - 1 and falls in the 0-based segment
    // `least(floor(x), n - 2)`.
    //
    // `__carto_ramp(name)`, the CASE over every library ramp, appears once
    // in the expanded body of `color_ramp`, bound to a lambda parameter.
    // A macro is expanded by substitution, and DuckDB binds the expanded
    // body when the macro is created, on every connection: written with
    // `__carto_ramp(name)` at each use of the stops (dozens, once nested
    // macros repeat their arguments), creating it took most of a second,
    // which every new render-thread connection paid (#27). The test
    // `helper_macros_expand_to_a_small_multiple_of_their_sql` bounds the
    // expanded bodies (#193).
    let segment = "least(floor(x), len(r) - 2)";
    let index = format!("CAST({segment} AS BIGINT)");
    vec![
        "CREATE OR REPLACE TEMP MACRO __carto_clamp01(x DOUBLE) AS \
           CASE WHEN x IS NULL THEN NULL ELSE greatest(0.0::DOUBLE, least(1.0::DOUBLE, x)) END"
            .to_string(),
        "CREATE OR REPLACE TEMP MACRO \
           interpolate_linear(t DOUBLE, t0 DOUBLE, v0 DOUBLE, t1 DOUBLE, v1 DOUBLE) AS \
           CASE WHEN t1 = t0 THEN v0 \
                ELSE v0 + (v1 - v0) * __carto_clamp01((t - t0) / (t1 - t0)) END"
            .to_string(),
        "CREATE OR REPLACE TEMP MACRO \
           step(t DOUBLE, v0 DOUBLE, t1 DOUBLE, v1 DOUBLE) AS \
             CASE WHEN t IS NULL THEN NULL WHEN t < t1 THEN v0 ELSE v1 END, \
           (t DOUBLE, v0 VARCHAR, t1 DOUBLE, v1 VARCHAR) AS \
             CASE WHEN t IS NULL THEN NULL WHEN t < t1 THEN v0 ELSE v1 END"
            .to_string(),
        "CREATE OR REPLACE TEMP MACRO \
           size_by_scale(base DOUBLE, scale DOUBLE, reference_scale DOUBLE) AS \
           CASE WHEN scale > 0 THEN base * reference_scale / scale ELSE base END"
            .to_string(),
        format!("CREATE OR REPLACE TEMP MACRO __carto_ramp(name VARCHAR) AS {ramps}"),
        // Channel `c` (1–3) of the stops `r` at `x` in 0..len(r) - 1.
        format!(
            "CREATE OR REPLACE TEMP MACRO __carto_ramp_channel(r INTEGER[][], x DOUBLE, c BIGINT) AS \
               CAST(round(interpolate_linear(x, \
                 {segment}, CAST(r[{index} + 1][c] AS DOUBLE), \
                 {segment} + 1, CAST(r[{index} + 2][c] AS DOUBLE))) AS INTEGER)"
        ),
        // The hex colour of the stops `r` at `x` in 0..len(r) - 1.
        "CREATE OR REPLACE TEMP MACRO __carto_ramp_hex(r INTEGER[][], x DOUBLE) AS \
           printf('#%02x%02x%02x', \
             __carto_ramp_channel(r, x, 1), \
             __carto_ramp_channel(r, x, 2), \
             __carto_ramp_channel(r, x, 3))"
            .to_string(),
        "CREATE OR REPLACE TEMP MACRO color_ramp(name VARCHAR, t DOUBLE) AS \
           list_transform([__carto_ramp(name)], \
             lambda r: __carto_ramp_hex(r, __carto_clamp01(t) * (len(r) - 1)))[1]"
            .to_string(),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use carto_core::{
        Color, Expr, FillSymbol, MarkerPlacement, MarkerShape, MarkerSymbol, StrokeSymbol, Symbol,
    };

    fn sql<T>(s: &str) -> Expr<T> {
        Expr::Sql { sql: s.into() }
    }

    const SOURCE: TableSource = TableSource {
        table: "countries",
        geometry_column: "geom",
        crs: "EPSG:4326",
        generalized: None,
        extra_where: None,
        feature_id_column: None,
        tile_geometry: false,
    };

    fn params() -> RenderParams<'static> {
        RenderParams {
            target_crs: "EPSG:8857",
            scale_denominator: 25_000_000.0,
            view_bbox: Bbox::new(-1.5, -2.0, 3.0, 4.25),
            window: None,
        }
    }

    fn rule(symbol: Symbol, filter: Option<&str>) -> Rule {
        Rule {
            name: "r".into(),
            filter: filter.map(str::to_string),
            min_scale: None,
            max_scale: None,
            symbol,
        }
    }

    /// A rule's whole SQL, without a generalized copy as before #11, and
    /// with one: the copy joined by feature id, its geometry read, tested
    /// against the window and projected, the rest the table's.
    #[test]
    fn tile_selection_keeps_fids_and_cannot_be_bypassed_by_a_rule_or() {
        let source = TableSource {
            table: "__carto_tiles_deadbeef",
            crs: "EPSG:3857",
            extra_where: Some("z=3 AND source_layer='water'"),
            feature_id_column: Some("fid"),
            tile_geometry: false,
            ..SOURCE
        };
        let mut style = carto_core::VectorStyle::default_polygon();
        style.rules[0].filter = Some("properties->>'class'='ocean' OR true".into());
        let query = compile(&style.rules[0], &source, &params());
        assert!(
            query
                .sql
                .starts_with("SELECT \"__carto_tiles_deadbeef\".\"fid\","),
            "{}",
            query.sql
        );
        assert!(
            query.sql.contains(
                "AND (z=3 AND source_layer='water') AND (properties->>'class'='ocean' OR true\n)"
            ),
            "{}",
            query.sql
        );
        assert!(
            compile(
                &style.rules[0],
                &TableSource {
                    crs: "EPSG:4326",
                    ..source
                },
                &params()
            )
            .repair_sql
            .unwrap()
            .contains("\"__carto_tiles_deadbeef\".\"fid\" IN")
        );
    }

    #[test]
    fn generalized_copies_change_only_the_geometry_read() {
        let rule = rule(
            Symbol {
                layers: vec![SymbolLayer::Fill(FillSymbol {
                    color: sql("color_ramp('viridis', pop / 1e7)"),
                    gradient: None,
                })],
            },
            Some("pop > 5"),
        );
        let same_crs = RenderParams {
            target_crs: "EPSG:4326",
            window: Some(Bbox::new(-1.0, -2.0, 12.0, 12.5)),
            ..params()
        };
        let raw = compile(&rule, &SOURCE, &same_crs);
        assert_eq!(
            raw.sql,
            "SELECT \"countries\".rowid, ST_AsGeoJSON(\"countries\".\"geom\") AS geom,\n  \
             CAST((color_ramp('viridis', pop / 1e7)\n) AS VARCHAR) AS p0\n\
             FROM \"countries\", (SELECT CAST(? AS DOUBLE) AS scale_denominator, \
             ST_MakeEnvelope(?, ?, ?, ?) AS view_bbox) AS __carto_params\n\
             WHERE ST_Intersects(\"countries\".\"geom\", ST_MakeEnvelope(-1e0, -2e0, 1.2e1, 1.25e1)) \
             AND (pop > 5\n)"
        );
        assert_eq!(raw.repair_sql, None);
        let generalized = TableSource {
            generalized: Some("countries__gen6"),
            ..SOURCE
        };
        let q = compile(&rule, &generalized, &same_crs);
        assert_eq!(
            q.sql,
            "SELECT \"countries\".rowid, ST_AsGeoJSON(__carto_gen.__carto_geom) AS geom,\n  \
             CAST((color_ramp('viridis', pop / 1e7)\n) AS VARCHAR) AS p0\n\
             FROM \"countries\" JOIN \"countries__gen6\" AS __carto_gen USING (rowid), \
             (SELECT CAST(? AS DOUBLE) AS scale_denominator, \
             ST_MakeEnvelope(?, ?, ?, ?) AS view_bbox) AS __carto_params\n\
             WHERE ST_Intersects(__carto_gen.__carto_geom, \
             ST_MakeEnvelope(-1e0, -2e0, 1.2e1, 1.25e1)) \
             AND ST_Intersects(\"countries\".\"geom\", \
             ST_MakeEnvelope(-1e0, -2e0, 1.2e1, 1.25e1)) AND (pop > 5\n)"
        );
        assert_eq!(q.params, raw.params);
        assert_eq!(q.slots, raw.slots);
        // Clipped and projected, the copy's geometry is what is clipped.
        let projected = compile(&rule, &generalized, &params());
        let clipped = try_clip_expr("__carto_gen.__carto_geom", "EPSG:4326", "EPSG:8857").unwrap();
        assert!(
            projected.sql.starts_with(&format!(
                "SELECT \"countries\".rowid, ST_AsGeoJSON(ST_Transform({clipped}, \
                 'EPSG:4326', 'EPSG:8857', true)) AS geom"
            )),
            "{}",
            projected.sql
        );
        assert!(!projected.sql.contains("\"countries\".\"geom\""));
    }

    #[test]
    fn constants_compile_to_a_geometry_only_query() {
        let style = carto_core::VectorStyle::default_polygon();
        let q = compile(&style.rules[0], &SOURCE, &params());
        assert!(q.slots.is_empty());
        assert!(!q.sql.contains(" AS p0"), "{}", q.sql);
        // The geometry is clipped to Equal Earth's domain, then projected.
        // The clip has no repair, which a second query makes where it fails
        // (#178).
        let g = "\"countries\".\"geom\"";
        let clipped = try_clip_expr(g, "EPSG:4326", "EPSG:8857").unwrap();
        assert!(
            q.sql.starts_with(&format!(
                "SELECT \"countries\".rowid, ST_AsGeoJSON(ST_Transform({clipped}, \
                 'EPSG:4326', 'EPSG:8857', true)) AS geom\nFROM"
            )),
            "{}",
            q.sql
        );
        assert!(!q.sql.contains("ST_MakeValid"));
        assert_eq!(
            q.repair_sql.as_deref(),
            Some(
                format!(
                    "SELECT \"countries\".rowid, ST_AsGeoJSON({}) FROM \"countries\" \
                     WHERE \"countries\".rowid IN ",
                    crate::db::transform_expr(g, "EPSG:4326", "EPSG:8857")
                )
                .as_str()
            )
        );
        assert!(q.repair_sql.as_ref().unwrap().contains("ST_MakeValid"));
        // The map CRS differs, so `view_bbox` is the view mapped into the
        // layer's CRS (evaluated in the db tests).
        assert!(
            q.sql.contains(
                "FROM \"countries\", (SELECT CAST(? AS DOUBLE) AS scale_denominator, \
                 (SELECT CASE"
            ),
            "{}",
            q.sql
        );
        // Bound: the scale, then for `view_bbox` the tolerance (twice), the
        // grid's origin and steps, and the view for the poles.
        let (tolerance, dx, dy) = (6.25e-3, 4.5 / 16.0, 6.25 / 16.0);
        assert_eq!(
            q.params,
            [
                2.5e7, tolerance, tolerance, -1.5, dx, -2.0, dy, -1.5, -2.0, 3.0, 4.25
            ]
            .map(Some)
        );
        assert_eq!(placeholders(&q.sql), q.params.len(), "{}", q.sql);
        assert!(
            q.sql
                .contains("ST_Transform(ST_Point(mx, my), 'EPSG:8857', 'EPSG:4326', true) AS s"),
            "{}",
            q.sql
        );
        // Features wholly outside the domain are left out; those the clip
        // fails for stay, to be counted.
        assert!(
            q.sql.ends_with(&format!(
                " AS view_bbox) AS __carto_params\nWHERE \"countries\".\"geom\" IS NOT NULL \
                 AND NOT coalesce(ST_IsEmpty({clipped}), false)"
            )),
            "{}",
            q.sql
        );
    }

    /// The parameters' alias is never the name of an imported table.
    #[test]
    fn the_parameter_alias_is_not_an_importable_table_name() {
        for name in [PARAMS_ALIAS, "params", "Params", "_carto_params"] {
            assert_ne!(crate::sanitize_table_name(name), PARAMS_ALIAS, "{name}");
        }
        let source = TableSource {
            table: "params",
            ..SOURCE
        };
        let q = compile(
            &carto_core::VectorStyle::default_polygon().rules[0],
            &source,
            &params(),
        );
        assert!(q.sql.contains("FROM \"params\", (SELECT"), "{}", q.sql);
        assert!(!q.sql.contains("AS params"), "{}", q.sql);
    }

    #[test]
    fn sql_properties_become_columns_in_symbol_order() {
        let symbol = Symbol {
            layers: vec![
                SymbolLayer::Fill(FillSymbol {
                    color: sql("color_ramp('viridis', pop / 20)"),
                    gradient: None,
                }),
                SymbolLayer::Stroke(StrokeSymbol {
                    color: Color::BLACK.into(),
                    width: sql("size_by_scale(1, scale_denominator, 1e7) -- thinner out"),
                    ..Default::default()
                }),
                SymbolLayer::Marker(MarkerSymbol {
                    shape: MarkerShape::Circle,
                    size: 4.0.into(),
                    fill: sql("'#ff0000'"),
                    stroke: Some(StrokeSymbol {
                        color: sql("'#000000'"),
                        width: 1.0.into(),
                        ..Default::default()
                    }),
                    rotation: sql("bearing"),
                    placement: MarkerPlacement::Vertices,
                    offset: 0.0.into(),
                    smooth: 0,
                }),
            ],
        };
        let q = compile(
            &rule(symbol, Some("pop > 5 -- big ones")),
            &SOURCE,
            &params(),
        );
        let found: Vec<_> = q.slots.iter().map(|s| (s.layer, s.property)).collect();
        assert_eq!(
            found,
            [
                (0, Property::FillColor),
                (1, Property::StrokeWidth),
                (2, Property::MarkerFill),
                (2, Property::MarkerStrokeColor),
                (2, Property::MarkerRotation),
            ]
        );
        assert!(q.sql.contains(
            "CAST((color_ramp('viridis', pop / 20)\n) AS VARCHAR) AS p0,\n  \
             TRY_CAST((size_by_scale(1, scale_denominator, 1e7) -- thinner out\n) AS DOUBLE) AS p1,\n  \
             CAST(('#ff0000'\n) AS VARCHAR) AS p2,\n  \
             CAST(('#000000'\n) AS VARCHAR) AS p3,\n  \
             TRY_CAST((bearing\n) AS DOUBLE) AS p4\nFROM"
        ));
        assert!(
            q.sql.ends_with("END), false) AND (pop > 5 -- big ones\n)"),
            "{}",
            q.sql
        );
        assert!(Property::MarkerFill.is_color() && !Property::MarkerSize.is_color());
    }

    /// Each SQL stop colour is a text column after its layer's colour; a
    /// constant stop costs nothing.
    #[test]
    fn gradient_stops_compile_to_colour_columns() {
        use carto_core::{GradientShape, GradientSpec, StopSpec};
        let gradient = |colors: Vec<Expr<Color>>| {
            Some(GradientSpec {
                kind: GradientShape::Linear { angle_deg: 90.0 },
                stops: colors
                    .into_iter()
                    .enumerate()
                    .map(|(i, color)| StopSpec {
                        offset: i as f64 / 2.0,
                        color,
                    })
                    .collect(),
            })
        };
        let symbol = Symbol {
            layers: vec![
                SymbolLayer::Fill(FillSymbol {
                    color: sql("fill_sql"),
                    gradient: gradient(vec![
                        Color::WHITE.into(),
                        sql("CASE WHEN name_len > 10 THEN '#0d47a1' END"),
                        Color::BLACK.into(),
                    ]),
                }),
                SymbolLayer::Stroke(StrokeSymbol {
                    gradient: gradient(vec![sql("a"), Color::BLACK.into(), sql("c")]),
                    ..StrokeSymbol::default()
                }),
            ],
        };
        let q = compile(&rule(symbol, None), &SOURCE, &params());
        let found: Vec<_> = q.slots.iter().map(|s| (s.layer, s.property)).collect();
        assert_eq!(
            found,
            [
                (0, Property::FillColor),
                (0, Property::FillGradientStop(1)),
                (1, Property::StrokeGradientStop(0)),
                (1, Property::StrokeGradientStop(2)),
            ]
        );
        assert!(
            q.sql.contains(
                "CAST((CASE WHEN name_len > 10 THEN '#0d47a1' END\n) AS VARCHAR) AS p1,\n  \
                 CAST((a\n) AS VARCHAR) AS p2"
            ),
            "{}",
            q.sql
        );
        assert!(Property::FillGradientStop(1).is_color());
        assert!(Property::StrokeGradientStop(0).is_text());
        assert_eq!(
            Property::FillGradientStop(1).label(),
            "fill gradient stop 2 color"
        );
        assert_eq!(
            Property::StrokeGradientStop(7).label(),
            "stroke gradient stop 8 color"
        );
    }

    #[test]
    fn label_text_compiles_to_text_and_constants_to_nothing() {
        let mut label = carto_core::LabelSymbol::new(sql("NAME"));
        label.priority = sql("POP_MAX");
        label.color = sql("'#222222'");
        let q = compile(
            &rule(
                Symbol {
                    layers: vec![SymbolLayer::Label(label.clone())],
                },
                None,
            ),
            &SOURCE,
            &params(),
        );
        let found: Vec<_> = q.slots.iter().map(|s| s.property).collect();
        assert_eq!(
            found,
            [
                Property::LabelText,
                Property::LabelColor,
                Property::LabelPriority
            ]
        );
        assert!(
            q.sql.contains(
                "CAST((NAME\n) AS VARCHAR) AS p0,\n  CAST(('#222222'\n) AS VARCHAR) AS p1,\n  \
                 TRY_CAST((POP_MAX\n) AS DOUBLE) AS p2\nFROM"
            ),
            "{}",
            q.sql
        );
        assert!(Property::LabelText.is_text() && !Property::LabelText.is_color());
        assert!(Property::LabelColor.is_text() && Property::LabelColor.is_color());
        assert!(!Property::LabelSize.is_text() && !Property::LabelPriority.is_text());

        // The halo's colour and width are columns too (#106).
        label.halo = Some(carto_core::LabelHalo {
            color: sql("CASE WHEN CAPITAL THEN '#ffff00' ELSE '#ffffff' END"),
            width: sql("POP_MAX / 1e7"),
        });
        let q = compile(
            &rule(
                Symbol {
                    layers: vec![SymbolLayer::Label(label.clone())],
                },
                None,
            ),
            &SOURCE,
            &params(),
        );
        let found: Vec<_> = q.slots.iter().map(|s| s.property).collect();
        assert_eq!(
            found[3..],
            [Property::LabelHaloColor, Property::LabelHaloWidth]
        );
        assert!(
            q.sql.contains(
                "CAST((CASE WHEN CAPITAL THEN '#ffff00' ELSE '#ffffff' END\n) AS VARCHAR) AS p3,\n  \
                 TRY_CAST((POP_MAX / 1e7\n) AS DOUBLE) AS p4\nFROM"
            ),
            "{}",
            q.sql
        );
        assert!(Property::LabelHaloColor.is_color() && !Property::LabelHaloWidth.is_text());
        assert_eq!(Property::LabelHaloWidth.label(), "label halo width");

        // A constant text is used as it is: no column.
        label.text = Expr::Constant("Atlantic Ocean".into());
        label.color = Color::BLACK.into();
        label.priority = 1.0.into();
        label.halo = Some(carto_core::LabelHalo::new(Color::WHITE, 1.5));
        let q = compile(
            &rule(
                Symbol {
                    layers: vec![SymbolLayer::Label(label)],
                },
                None,
            ),
            &SOURCE,
            &params(),
        );
        assert!(q.slots.is_empty());
    }

    #[test]
    fn same_crs_skips_the_transform_and_blank_filters_are_ignored() {
        let style = carto_core::VectorStyle::default_line();
        let p = RenderParams {
            target_crs: "EPSG:4326",
            scale_denominator: f64::NAN,
            ..params()
        };
        let q = compile(
            &rule(style.rules[0].symbol.clone(), Some("  ")),
            &SOURCE,
            &p,
        );
        assert!(q.sql.contains("ST_AsGeoJSON(\"countries\".\"geom\")"));
        assert!(
            q.sql.contains(
                "(SELECT CAST(? AS DOUBLE) AS scale_denominator, \
                 ST_MakeEnvelope(?, ?, ?, ?) AS view_bbox) AS __carto_params"
            ),
            "one CRS: view_bbox is the view; {}",
            q.sql
        );
        // A scale that is not a number is bound as NULL.
        assert_eq!(
            q.params,
            [None, Some(-1.5), Some(-2.0), Some(3.0), Some(4.25)]
        );
        assert_eq!(placeholders(&q.sql), q.params.len());
        assert!(!q.sql.contains(" AND "));
    }

    /// The scale and the view are bound, not written into the SQL: a rule
    /// compiles to the same SQL at every scale and view, and only the
    /// parameters differ. Style SQL refers to them by name either way.
    #[test]
    fn render_parameters_are_bound() {
        let symbol = Symbol {
            layers: vec![SymbolLayer::Fill(FillSymbol {
                color: sql("step(scale_denominator, '#ff0000', 1e7, '#0000ff')"),
                gradient: None,
            })],
        };
        let rule = rule(symbol, Some("ST_Intersects(geom, view_bbox)"));
        for target_crs in ["EPSG:4326", "EPSG:3857", "EPSG:8857"] {
            let near = RenderParams {
                target_crs,
                ..params()
            };
            let far = RenderParams {
                scale_denominator: 1e9,
                view_bbox: Bbox::new(-170.0, -80.0, 170.0, 80.0),
                ..near
            };
            let (a, b) = (
                compile(&rule, &SOURCE, &near),
                compile(&rule, &SOURCE, &far),
            );
            assert_eq!(a.sql, b.sql, "{target_crs}");
            assert_ne!(a.params, b.params, "{target_crs}");
            assert_eq!((a.params[0], b.params[0]), (Some(2.5e7), Some(1e9)));
            assert_eq!(placeholders(&a.sql), a.params.len(), "{target_crs}");
            assert!(
                !a.sql.contains("2.5e7") && !a.sql.contains("-1.5e0"),
                "{}",
                a.sql
            );
        }
    }

    /// How many `?`s `sql` has (the tests' style SQL has none in strings).
    fn placeholders(sql: &str) -> usize {
        sql.matches('?').count()
    }

    /// A window selects the features as an `ST_Intersects` of the column
    /// and a literal rectangle, instead of `IS NOT NULL`, and the domain
    /// test then also refers to the parameters, so that DuckDB can answer
    /// the window from the R-tree index (`db::tests` checks the plan).
    #[test]
    fn windows_are_literal_rectangles() {
        let style = carto_core::VectorStyle::default_polygon();
        let windowed = RenderParams {
            window: Some(Bbox::new(-10.0, 35.0, 30.0, 60.5)),
            ..params()
        };
        let q = compile(
            &rule(style.rules[0].symbol.clone(), None),
            &SOURCE,
            &windowed,
        );
        assert!(
            q.sql.contains(
                "\nWHERE ST_Intersects(\"countries\".\"geom\", \
                 ST_MakeEnvelope(-1e1, 3.5e1, 3e1, 6.05e1)) AND (NOT coalesce(ST_IsEmpty("
            ),
            "{}",
            q.sql
        );
        assert!(q.sql.contains("OR __carto_params.view_bbox IS NULL)"));
        let filter = &q.sql[q.sql.find("\nWHERE").unwrap()..];
        assert!(!filter.contains("IS NOT NULL"), "{filter}");
        let whole = compile(
            &rule(style.rules[0].symbol.clone(), None),
            &SOURCE,
            &params(),
        );
        // The window is written in, not bound: the parameters are the same.
        assert_eq!(q.params, whole.params);
        assert!(
            whole.sql.contains(
                "\nWHERE \"countries\".\"geom\" IS NOT NULL AND NOT coalesce(ST_IsEmpty("
            )
        );
        assert!(!whole.sql.contains("ST_Intersects(\"countries\".\"geom\""));
    }

    /// Every public macro the helper SQL creates is listed, then the
    /// render parameters, and nothing else.
    #[test]
    fn helper_names_list_every_public_macro_and_parameter() {
        let names = helper_names();
        for statement in helper_macros_sql() {
            let name = macro_name(&statement).expect("a CREATE MACRO statement");
            assert_eq!(names.contains(&name), !name.starts_with("__"), "{name}");
        }
        for name in [
            "color_ramp",
            "interpolate_linear",
            "step",
            "size_by_scale",
            "scale_denominator",
            "view_bbox",
        ] {
            assert!(names.contains(&name), "{name}: {names:?}");
        }
        assert_eq!(names[names.len() - 2..], RENDER_PARAMETERS);
        // The parameters are the columns `compile` gives them.
        let q = compile(
            &carto_core::VectorStyle::default_line().rules[0],
            &SOURCE,
            &params(),
        );
        for name in RENDER_PARAMETERS {
            assert!(q.sql.contains(&format!(" AS {name}")), "{name}");
        }
    }

    /// The probe rule puts the expression in the property asked for and
    /// nothing else in SQL, whatever the property.
    #[test]
    fn probe_rules_carry_one_expression() {
        use Property::*;
        let all = [
            FillColor,
            StrokeColor,
            StrokeWidth,
            MarkerSize,
            MarkerOffset,
            MarkerFill,
            MarkerStrokeColor,
            MarkerStrokeWidth,
            MarkerRotation,
            SvgMarkerSize,
            SvgMarkerOffset,
            SvgMarkerRotation,
            SvgMarkerFill,
            SvgMarkerStroke,
            LabelText,
            LabelSize,
            LabelColor,
            LabelPriority,
            LabelHaloColor,
            LabelHaloWidth,
            FillGradientStop(0),
            FillGradientStop(3),
            StrokeGradientStop(1),
            StrokeGradientStop(7),
        ];
        for property in all {
            let rule = probe_rule(Some("x > 1"), Some((property, "expr")));
            assert_eq!(rule.filter.as_deref(), Some("x > 1"));
            let q = compile(&rule, &SOURCE, &params());
            let found: Vec<_> = q
                .slots
                .iter()
                .map(|s| (s.property, s.sql.as_str()))
                .collect();
            assert_eq!(found, [(property, "expr")], "{property:?}");
        }
        let bare = probe_rule(None, None);
        assert!(bare.symbol.layers.is_empty() && bare.filter.is_none());
    }

    #[test]
    fn ramps_have_valid_stops() {
        let sql = helper_macros_sql().join(";\n");
        assert!(sql.contains(
            "WHEN 'viridis' THEN [[68, 1, 84], [71, 45, 123], [59, 82, 139], [44, 114, 142], \
             [33, 144, 140], [39, 173, 129], [93, 200, 99], [170, 220, 50], [253, 231, 37]]"
        ));
        // Every library ramp, by its lower-cased name.
        for ramp in carto_core::library::ramps() {
            let name = ramp.name.to_lowercase();
            assert!(sql.contains(&format!("WHEN '{name}' THEN [[")), "{name}");
        }
    }

    fn ramp_db() -> Option<crate::Database> {
        crate::Database::open_in_memory()
            .map_err(|e| eprintln!("skipping: spatial extension unavailable ({e})"))
            .ok()
    }

    fn ramp_colors(db: &crate::Database, calls: &[(&str, &str)]) -> Vec<Option<String>> {
        let columns: Vec<String> = calls
            .iter()
            .enumerate()
            .map(|(i, (name, t))| format!("color_ramp('{name}', {t}) AS c{i}"))
            .collect();
        let row = db
            .query_json(&format!("SELECT {}", columns.join(", ")))
            .unwrap();
        let row: serde_json::Value = serde_json::from_str(&row[0]).unwrap();
        (0..calls.len())
            .map(|i| row[format!("c{i}")].as_str().map(str::to_string))
            .collect()
    }

    /// The four ramps `color_ramp` had before the style library, at points
    /// between their stops, as the 9-stop macro computed them.
    #[test]
    fn the_original_ramps_interpolate_as_before() {
        let Some(db) = ramp_db() else { return };
        let expected = [
            (
                "viridis",
                [
                    "#2d718e", "#21908c", "#472c7a", "#bbde2f", "#440557", "#fce725",
                ],
            ),
            (
                "magma",
                [
                    "#802581", "#b63679", "#1d1146", "#fece92", "#020109", "#fcfdbf",
                ],
            ),
            (
                "blues",
                [
                    "#a0cbe2", "#6baed6", "#deebf7", "#084a92", "#f5fafe", "#08306b",
                ],
            ),
            (
                "greens",
                [
                    "#a3da9c", "#74c476", "#e5f5e0", "#006529", "#f6fbf3", "#00441b",
                ],
            ),
        ];
        let ts = ["0.37", "0.5", "0.123", "0.9", "0.01", "0.999"];
        for (name, colors) in expected {
            let calls: Vec<_> = ts.iter().map(|t| (name, *t)).collect();
            let got = ramp_colors(&db, &calls);
            let want: Vec<_> = colors.iter().map(|c| Some(c.to_string())).collect();
            assert_eq!(got, want, "{name}");
        }
    }

    /// Ramps of other lengths than 9: the 11 stops of a diverging scheme,
    /// the 12 of a qualitative one, names in any case; `NULL` for an unknown
    /// name.
    #[test]
    fn ramps_of_any_length_interpolate() {
        let Some(db) = ramp_db() else { return };
        let got = ramp_colors(
            &db,
            &[
                ("RdBu", "0.5"),
                ("rdbu", "0"),
                ("RDBU", "1"),
                // Halfway between the first two of 11 stops.
                ("RdBu", "0.05"),
                ("Set3", "1"),
                ("Set3", "1 / 11"),
                ("hypsometric-muted", "0"),
                ("inferno", "1"),
                ("no-such-ramp", "0.5"),
                ("RdBu", "NULL"),
            ],
        );
        let want = [
            Some("#f7f7f7"),
            Some("#67001f"),
            Some("#053061"),
            Some("#8d0c25"),
            Some("#ffed6f"),
            Some("#ffffb3"),
            Some("#a9b89a"),
            Some("#fcffa4"),
            None,
            None,
        ];
        let want: Vec<_> = want.iter().map(|c| c.map(str::to_string)).collect();
        assert_eq!(got, want);
    }

    /// The length of each helper macro's body (each overload's) once DuckDB
    /// has expanded the macros it calls: the bound expression of a call
    /// with column arguments of the parameters' types, as `EXPLAIN` prints
    /// it with the optimizer off (so nothing is folded away).
    fn expanded_macro_sizes(db: &crate::Database) -> Vec<(String, usize)> {
        // A connection of its own, so the pragma goes with it.
        let db = db.try_clone().unwrap();
        let conn = db.conn();
        conn.execute_batch("PRAGMA disable_optimizer").unwrap();
        let mut overloads = conn
            .prepare(
                "SELECT function_name, len(parameters), \
                   array_to_string(parameter_types, '|') \
                 FROM duckdb_functions() \
                 WHERE function_type = 'macro' AND database_name = 'temp' \
                 ORDER BY ALL",
            )
            .unwrap();
        let overloads: Vec<(String, usize, Option<String>)> = overloads
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        let helpers: Vec<_> = helper_macros_sql()
            .iter()
            .map(|s| macro_name(s).unwrap().to_string())
            .collect();
        let mut sizes = Vec::new();
        for (name, arity, types) in overloads {
            if !helpers.contains(&name) {
                continue;
            }
            let types: Vec<&str> = types.as_deref().unwrap_or("").split('|').collect();
            let args: Vec<String> = (0..arity)
                .map(|i| match types.get(i).filter(|t| !t.is_empty()) {
                    Some(ty) => format!("CAST(NULL AS {ty}) AS p{i}"),
                    None => format!("NULL AS p{i}"),
                })
                .collect();
            let params: Vec<String> = (0..arity).map(|i| format!("p{i}")).collect();
            let sql = format!(
                "EXPLAIN (FORMAT JSON) SELECT {name}({}) FROM (SELECT {}) AS args",
                params.join(", "),
                args.join(", ")
            );
            let plan: String = conn
                .query_row(&sql, [], |r| r.get(1))
                .unwrap_or_else(|e| panic!("{sql}: {e}"));
            let plan: serde_json::Value = serde_json::from_str(&plan).unwrap();
            let projection = &plan[0]["extra_info"]["Projections"];
            let size = match projection {
                serde_json::Value::String(s) => s.len(),
                other => other.to_string().len(),
            };
            sizes.push((name, size));
        }
        sizes
    }

    /// Every connection (`Database::try_clone`: the render thread, each
    /// layer worker) registers the helper macros, and DuckDB binds a macro's
    /// body, with the macros it calls expanded by substitution, when the
    /// macro is created: registering costs in proportion to the expanded
    /// bodies. A macro that repeats a parameter standing for a large
    /// argument multiplies it. #183's first `color_ramp` repeated the CASE
    /// over every library ramp dozens of times and made opening a
    /// connection a hundred times slower, which only the 1M-point scene
    /// benchmark noticed (#193). Bound the expanded bodies by a small
    /// multiple of the SQL that writes them, which grows with the library
    /// on its own.
    #[test]
    fn helper_macros_expand_to_a_small_multiple_of_their_sql() {
        let Some(db) = ramp_db() else { return };
        let sizes = expanded_macro_sizes(&db);
        let names: Vec<_> = sizes.iter().map(|(n, _)| n.as_str()).collect();
        for statement in helper_macros_sql() {
            let name = macro_name(&statement).unwrap();
            assert!(names.contains(&name), "{name} not measured: {names:?}");
        }
        let expanded: usize = sizes.iter().map(|(_, s)| s).sum();
        let written: usize = helper_macros_sql().iter().map(String::len).sum();
        // About 3.8 today (the bound expressions spell out their casts, and
        // `color_ramp` holds the ramp CASE that `__carto_ramp` is); passing
        // `__carto_ramp(name)` to `__carto_ramp_hex` instead of binding it
        // to a lambda parameter makes it about 136.
        let limit = 8 * written;
        eprintln!("expanded {expanded} bytes from {written} written: {sizes:?}");
        assert!(
            expanded <= limit,
            "the helper macros expand to {expanded} bytes, more than {limit} \
             (8 × the {written} bytes that write them), which every new \
             connection pays to register: does a macro repeat a parameter \
             that stands for a large argument? Bind it once (a lambda \
             parameter, as color_ramp does). Per macro: {sizes:?}"
        );
    }

    /// A generous ceiling on opening a connection, which registers the
    /// helper macros: about 8 ms in a debug build, against 800 ms with the
    /// repeated ramp of #193. The best of three, to ride out a busy machine;
    /// the expanded sizes above are the precise check.
    #[test]
    fn connections_open_quickly() {
        let Some(db) = ramp_db() else { return };
        let best = (0..3)
            .map(|_| {
                let start = std::time::Instant::now();
                drop(db.try_clone().unwrap());
                start.elapsed()
            })
            .min()
            .unwrap();
        assert!(
            best < std::time::Duration::from_millis(150),
            "opening a connection took {best:?}"
        );
    }
}
