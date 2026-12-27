//! Numeric distance operations share measurement's projection suitability,
//! unit conversion and horizontal XY contract. User expressions are only
//! executed as a guarded SELECT. The buffer SQL never interpolates one.
use super::*;
use carto_core::{
    Bbox,
    measurement::{MeasurementMethod, MeasurementPolicy},
};

const MAX_FEATURES: u64 = 256;
const MAX_SAMPLES: usize = 64;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SpatialProjection {
    pub target_crs: String,
    pub metres_per_unit: f64,
    pub max_sampled_scale_error: f64,
    pub suggested: bool,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DistanceSample {
    pub key: String,
    pub length: Option<f64>,
    pub area: Option<f64>,
    pub distance: Option<f64>,
    pub nearest: Option<String>,
    pub ties: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DistanceReview {
    pub source_snapshot: String,
    pub method: MeasurementMethod,
    pub unit: DistanceUnit,
    pub projection: Option<SpatialProjection>,
    /// Maximum circular-arc sagitta for the selected quadrant segmentation
    /// in the declared distance unit. Excludes projection distortion.
    pub max_chord_error: Option<f64>,
    pub collapsed_keys: Vec<String>,
    pub unmatched: u64,
    pub tied: u64,
    pub samples: Vec<DistanceSample>,
}

fn located(crs: &str, bounds: Bbox) -> Result<Bbox, DataError> {
    let horizontal = Crs::parse_auth_string(crs);
    let area = crate::terrain::projection::locate_bounds(&horizontal, bounds)
        .map_err(|e| invalid(e.to_string()))?;
    if !area.has_finite_bounds() || area.width() >= 180. || area.min_y < -80. || area.max_y > 84. {
        return Err(invalid(
            "Split global, polar or antimeridian-spanning layers before local planar processing",
        ));
    }
    Ok(area)
}

fn inspect(source: &str, area: Bbox, target: Option<&str>) -> Result<SpatialProjection, DataError> {
    let info = crate::measurement::inspect_processing_crs(source, area, target)
        .map_err(|e| invalid(e.to_string()))?;
    Ok(projection_summary(&info))
}

fn projection_summary(
    info: &carto_core::measurement::ProcessingCrsInspection,
) -> SpatialProjection {
    let reason = if info.suggested {
        "One local UTM zone contains the source extent."
    } else {
        "The projection covers the working extent."
    };
    SpatialProjection {
        target_crs: info.target_crs.clone(),
        metres_per_unit: info.metres_per_unit,
        max_sampled_scale_error: info.max_sampled_scale_error,
        suggested: info.suggested,
        reason: format!(
            "{reason} Maximum sampled scale error {:.4}% (limit 1%).",
            100. * info.max_sampled_scale_error
        ),
    }
}

fn extent(db: &Database, source: &str, geom: &str, filter: &str) -> Result<Bbox, DataError> {
    let query=format!("SELECT system.main.min(system.main.ST_XMin({geom})),system.main.min(system.main.ST_YMin({geom})),
        system.main.max(system.main.ST_XMax({geom})),system.main.max(system.main.ST_YMax({geom})) FROM {source} {filter}");
    let area = db.conn().query_row(&query, [], |r| {
        Ok(Bbox::new(r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
    })?;
    if !area.has_finite_bounds() {
        return Err(invalid("A finite feature extent is required"));
    }
    Ok(area)
}

pub fn suggest(
    db: &Database,
    input: &ExtractInput,
    crs: &str,
) -> Result<SpatialProjection, DataError> {
    let plan = input.estimate(db)?;
    if plan.rows == 0 {
        return Err(invalid("Choose a nonempty layer"));
    }
    let area = extent(db, &plan.qualified, &quote_ident(&input.geometry), "")?;
    inspect(crs, located(crs, area)?, None)
}

pub(super) fn validate_extent(
    db: &Database,
    spec: &SpatialProcess,
    source: &str,
    geom: &str,
    filter: &str,
    crs: &str,
    count: u64,
) -> Result<Option<Bbox>, DataError> {
    use SpatialOperation::*;
    if count == 0
        || !matches!(
            spec.operation,
            Buffer { .. }
                | NearestJoin { .. }
                | Nearest { .. }
                | Measure {
                    method: MeasurementMethod::Planar,
                    ..
                }
        )
    {
        return Ok(None);
    }
    let area = located(crs, extent(db, source, geom, filter)?)?;
    if matches!(spec.operation, NearestJoin { .. } | Nearest { .. }) {
        inspect(crs, area, Some(&spec.crs().to_auth_string()))?;
    }
    Ok(Some(area))
}

fn projected(
    spec: &SpatialProcess,
    source_crs: &str,
    left: &Working,
    right: Option<&Working>,
) -> Result<SpatialProjection, DataError> {
    let mut area = left
        .coverage
        .ok_or_else(|| invalid("Choose nonempty features for planar processing"))?;
    if let Some(second) = right.and_then(|r| r.coverage) {
        area.expand_to_include(&second);
    }
    inspect(source_crs, area, Some(&spec.crs().to_auth_string()))
}

fn sample(key: String) -> DistanceSample {
    DistanceSample {
        key,
        length: None,
        area: None,
        distance: None,
        nearest: None,
        ties: None,
    }
}

// Restrict the field calculator grammar to arithmetic on numeric attributes.
// Rebuild the expression from the parser's tree, excluding subqueries,
// arbitrary functions, aliases, row-number lookups and volatile inputs.
fn arithmetic(
    node: &serde_json::Value,
    fields: &[DerivedColumn],
    depth: usize,
) -> Result<String, DataError> {
    let unsupported =
        || invalid("Use numeric fields and constants with +, -, *, /, % or parentheses");
    if depth > 24 {
        return Err(unsupported());
    }
    match node["class"].as_str() {
        Some("COLUMN_REF") => {
            let Some([name]) = node["column_names"].as_array().map(Vec::as_slice) else {
                return Err(unsupported());
            };
            let field = column(fields, name.as_str().ok_or_else(unsupported)?)?;
            if !numeric(&field.data_type) {
                return Err(unsupported());
            }
            Ok(format!("{}::DOUBLE", quote_ident(&field.name)))
        }
        Some("CONSTANT") => {
            let data = &node["value"];
            let mut value = data["value"].as_f64().ok_or_else(unsupported)?;
            if let Some(scale) = data["type"]["type_info"]["scale"].as_i64() {
                let scale = i32::try_from(scale).map_err(|_| unsupported())?;
                value /= 10_f64.powi(scale);
            }
            if !value.is_finite() {
                return Err(unsupported());
            }
            Ok(format!("({value}::DOUBLE)"))
        }
        Some("FUNCTION") if node["is_operator"] == true => {
            let op = node["function_name"].as_str().ok_or_else(unsupported)?;
            let child = |c| arithmetic(c, fields, depth + 1);
            match node["children"].as_array().map(Vec::as_slice) {
                Some([x]) if matches!(op, "+" | "-") => Ok(format!("({op}{})", child(x)?)),
                Some([x, y]) if matches!(op, "+" | "-" | "*" | "/" | "%") => {
                    Ok(format!("({} {op} {})", child(x)?, child(y)?))
                }
                _ => Err(unsupported()),
            }
        }
        _ => Err(unsupported()),
    }
}

fn radius_sql(db: &Database, left: &Working, radius: &Radius) -> Result<String, DataError> {
    match radius {
        Radius::Fixed { value } => Ok(format!("({value}::DOUBLE)")),
        Radius::Field { field } => {
            if !numeric(&column(&left.fields, field)?.data_type) {
                return Err(invalid("Choose a numeric distance field"));
            }
            Ok(format!("{}::DOUBLE", quote_ident(field)))
        }
        Radius::Expression { expression } => {
            let raw = left.table.trim_matches('"');
            let query = format!("SELECT ({expression}\n) AS radius FROM {}", left.table);
            crate::db::one_select(db.parser()?, &query, 0, &[raw])?;
            let tree: String = db.parser()?.query_row(
                "SELECT json_serialize_sql(CAST(? AS VARCHAR))",
                [&query],
                |r| r.get(0),
            )?;
            let tree: serde_json::Value =
                serde_json::from_str(&tree).map_err(|e| invalid(e.to_string()))?;
            let node = &tree["statements"][0]["node"];
            let Some([expr]) = node["select_list"].as_array().map(Vec::as_slice) else {
                return Err(invalid("Use one radius expression"));
            };
            if expr["alias"] != "radius" || node["from_table"]["table_name"] != raw {
                return Err(invalid(
                    "Only arithmetic in a single distance expression is supported",
                ));
            }
            let sql = arithmetic(expr, &left.fields, 0)?;
            db.check_column_expr(raw, &sql, Some("DOUBLE"))?;
            Ok(sql)
        }
    }
}

fn buffer(
    stage: &Stage<'_>,
    left: &Working,
    settings: &BufferSettings,
    review: &mut DistanceReview,
) -> Result<String, DataError> {
    let db = stage.db;
    let distance = radius_sql(db, left, &settings.radius)?;
    let projection = review
        .projection
        .as_ref()
        .ok_or_else(|| invalid("Buffers require a projected CRS"))?;
    let factor = settings.unit.metres() / projection.metres_per_unit;
    let segments = settings.segments;
    let cap = match settings.cap {
        EndCap::Round => "CAP_ROUND",
        EndCap::Flat => "CAP_FLAT",
        EndCap::Square => "CAP_SQUARE",
    };
    let join = match settings.join {
        BufferJoin::Round => "JOIN_ROUND",
        BufferJoin::Mitre => "JOIN_MITRE",
        BufferJoin::Bevel => "JOIN_BEVEL",
    };
    let sql = format!(
        "SELECT bc_feature,{distance},system.main.ST_NPoints(bc_shape) FROM {} ORDER BY bc_feature",
        left.table
    );
    let mut stmt = db.conn().prepare(&sql)?;
    let mut rows = stmt.query([])?;
    let mut max_distance = 0_f64;
    let mut cost = 0u64;
    while let Some(row) = rows.next()? {
        let key: String = row.get(0)?;
        let value = row
            .get::<_, Option<f64>>(1)?
            .ok_or_else(|| invalid(format!("Null buffer distance for {key}")))?;
        if !value.is_finite()
            || value == 0.
            || (value < 0. && (!settings.allow_erosion || left.dimension != Some(2)))
        {
            return Err(invalid(format!(
                "Use a finite nonzero distance for {key}. Only polygon erosion allows negative distances."
            )));
        }
        max_distance = max_distance.max(value.abs());
        cost += row.get::<_, u64>(2)? * 4 * u64::from(segments);
        if review.samples.len() < MAX_SAMPLES {
            review.samples.push(DistanceSample {
                distance: Some(value),
                ..sample(key)
            })
        }
    }
    if cost > 1_000_000 || max_distance * settings.unit.metres() > 100_000. {
        return Err(invalid(
            "Reduce the selection, segment count or radius. Buffers support a 100 km radius and one million estimated arc vertices.",
        ));
    }
    // Full circles divide exactly. GEOS may round the segment count of
    // partial arcs down to the nearest integer, stretching one step by 50%.
    let stretch = if left.dimension == Some(0) { 1. } else { 1.5 };
    review.max_chord_error = Some(
        max_distance * (1. - (stretch * std::f64::consts::PI / (4. * f64::from(segments))).cos()),
    );
    let table = quote_ident(&format!("{}_buffers", stage.target));
    let limit = settings.mitre_limit;
    db.conn().execute_batch(&format!(
        "CREATE TEMP TABLE {table} AS SELECT *,{distance} AS bc_distance,
        system.main.ST_Buffer(bc_shape,({distance})*{factor}, {segments}, '{cap}', '{join}', {limit}) AS bc_buffer FROM {}",left.table
    ))?;
    let mut stmt=db.conn().prepare(&format!("SELECT bc_feature FROM {table} WHERE bc_buffer IS NULL OR system.main.ST_IsEmpty(bc_buffer) ORDER BY bc_feature"))?;
    review.collapsed_keys = stmt
        .query_map([], |r| r.get(0))?
        .collect::<duckdb::Result<Vec<String>>>()?;
    if review.collapsed_keys.len() as u64 != left.count {
        let crs = &projection.target_crs;
        let area = extent(db, &table, "bc_buffer", "")?;
        inspect(crs, located(crs, area)?, Some(crs))?;
    }
    let keep = "WHERE a.bc_buffer IS NOT NULL AND NOT system.main.ST_IsEmpty(a.bc_buffer)";
    if settings.dissolve {
        Ok(format!(
            "SELECT {MEMBER_KEYS} AS bc_left_ids,'[]' AS bc_right_ids,system.main.ST_Union_Agg(a.bc_buffer ORDER BY a.bc_feature) AS bc_result FROM {table} a {keep} HAVING system.main.count(*)>0"
        ))
    } else {
        Ok(format!(
            "SELECT {SINGLE_LEFT} AS bc_left_ids,'[]' AS bc_right_ids,a.bc_buffer AS bc_result,a.bc_distance {} FROM {table} a {keep}",
            attrs(&left.fields, "a")
        ))
    }
}

fn measure(
    stage: &Stage<'_>,
    left: &Working,
    source_crs: &str,
    spec: &SpatialProcess,
    review: &mut DistanceReview,
) -> Result<String, DataError> {
    let db = stage.db;
    let source = stage.input.estimate(db)?.qualified;
    let key = stage.input.key_expr();
    let geometry = quote_ident(&stage.input.geometry);
    let policy = MeasurementPolicy {
        method: review.method,
        processing_crs: (review.method == MeasurementMethod::Planar)
            .then(|| spec.crs().to_auth_string()),
        ..Default::default()
    };
    let area = if let Some(coverage) = left.coverage {
        coverage
    } else {
        let bounds = extent(db, &source, &geometry, stage.filter)?;
        let mut aoi =
            crate::terrain::projection::locate_bounds(&Crs::parse_auth_string(source_crs), bounds)
                .map_err(|e| invalid(e.to_string()))?;
        if aoi.max_x < aoi.min_x {
            aoi.min_x = -180.;
            aoi.max_x = 180.;
        }
        aoi
    };
    let batch = crate::measurement::MeasurementBatch::new(source_crs, area, &policy)
        .map_err(|e| invalid(e.to_string()))?;
    review.projection = batch.planar.as_ref().map(projection_summary);
    let mut stmt = db.conn().prepare(&format!(
        "SELECT {key},system.main.ST_AsWKB({geometry}) FROM {source} {} ORDER BY {key}",
        stage.filter
    ))?;
    let mut rows = stmt.query([])?;
    let mut values = Vec::new();
    let factor = review.unit.metres();
    while let Some(row) = rows.next()? {
        stage
            .control
            .check_cancelled()
            .map_err(|_| invalid("cancelled"))?;
        let key: String = row.get(0)?;
        let bytes: Vec<u8> = row.get(1)?;
        let (length_m, area_m2) = batch
            .measure_wkb(&bytes)
            .map_err(|e| invalid(e.to_string()))?;
        let length = length_m / factor;
        let area = area_m2 / factor.powi(2);
        values.push((key.clone(), length, area));
        if review.samples.len() < MAX_SAMPLES {
            review.samples.push(DistanceSample {
                length: Some(length),
                area: Some(area),
                ..sample(key)
            })
        }
    }
    let table = quote_ident(&format!("{}_measure", stage.target));
    db.conn().execute_batch(&format!(
        "CREATE TEMP TABLE {table} (k VARCHAR PRIMARY KEY,bc_length DOUBLE,bc_area DOUBLE)"
    ))?;
    let mut insert = db
        .conn()
        .prepare(&format!("INSERT INTO {table} VALUES (?,?,?)"))?;
    for (key, length, area) in values {
        insert.execute(duckdb::params![key, length, area])?;
    }
    Ok(format!(
        "SELECT {SINGLE_LEFT} AS bc_left_ids,'[]' AS bc_right_ids,a.bc_shape AS bc_result,m.bc_length,m.bc_area {} FROM {} a JOIN {table} m ON m.k=a.bc_feature",
        attrs(&left.fields, "a"),
        left.table
    ))
}

fn nearest(
    stage: &Stage<'_>,
    left: &Working,
    right: &Working,
    maximum: Option<f64>,
    operation: &SpatialOperation,
    review: &mut DistanceReview,
) -> Result<String, DataError> {
    let scale = review
        .projection
        .as_ref()
        .ok_or_else(|| invalid("Choose a planar method"))?
        .metres_per_unit
        / review.unit.metres();
    let condition = maximum
        .map(|value| format!("WHERE distance<={value}"))
        .unwrap_or_default();
    let table = quote_ident(&format!("{}_nearest", stage.target));
    // For bounded searches use the indexed envelope as a conservative
    // candidate filter. Only exact GEOS distances decide the inclusive cut.
    let candidates = match maximum.map(|value| value / scale) {
        Some(limit) if limit <= 100_000_000. => {
            let radius = limit + 1e-6;
            format!(
                "JOIN {} b ON system.main.ST_Intersects(system.main.ST_Expand(a.bc_shape,{radius}),b.bc_shape)",
                right.table
            )
        }
        _ => format!("CROSS JOIN {} b", right.table),
    };
    let (join, extra) = if let SpatialOperation::NearestJoin {
        prefix,
        keep_unmatched,
        ..
    } = operation
    {
        let columns = prefixed(left, right, prefix)?;
        let join = if *keep_unmatched { "LEFT JOIN" } else { "JOIN" };
        (
            format!("{join} {} b ON b.bc_feature=n.bc_nearest", right.table),
            columns,
        )
    } else {
        (String::new(), String::new())
    };
    stage.db.conn().execute_batch(&format!("CREATE TEMP TABLE {table} AS
        WITH pairs AS MATERIALIZED (
            SELECT a.bc_feature AS k,b.bc_feature AS other,system.main.ST_Distance_GEOS(a.bc_shape,b.bc_shape)*{scale} AS distance
            FROM {} a {candidates}
        ), closest AS (
            SELECT * FROM pairs {condition} QUALIFY distance=system.main.min(distance) OVER (PARTITION BY k)
        )
        SELECT k,system.main.min(other) AS bc_nearest,system.main.min(distance) AS bc_distance,
          system.main.count(*) AS bc_ties,
          system.main.to_json(system.main.list(other ORDER BY other))::VARCHAR AS ids
        FROM closest GROUP BY k",left.table))?;
    let mut stmt = stage.db.conn().prepare(&format!(
        "SELECT a.bc_feature,n.bc_nearest,n.bc_distance,coalesce(n.bc_ties,0)
        FROM {} a LEFT JOIN {table} n ON n.k=a.bc_feature ORDER BY a.bc_feature",
        left.table
    ))?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let count: u64 = row.get(3)?;
        review.unmatched += u64::from(count == 0);
        review.tied += u64::from(count > 1);
        if review.samples.len() < MAX_SAMPLES {
            review.samples.push(DistanceSample {
                nearest: row.get(1)?,
                distance: row.get(2)?,
                ties: Some(count),
                ..sample(row.get(0)?)
            });
        }
    }
    Ok(format!("SELECT {SINGLE_LEFT} AS bc_left_ids,coalesce(n.ids,'[]') AS bc_right_ids,a.bc_shape AS bc_result,
        n.bc_nearest,n.bc_distance,coalesce(n.bc_ties,0) AS bc_ties {} {extra} FROM {} a LEFT JOIN {table} n ON n.k=a.bc_feature {join}",attrs(&left.fields,"a"),left.table))
}

pub(super) fn prepare(
    stage: &Stage<'_>,
    spec: &SpatialProcess,
    source_crs: &str,
    left: &Working,
    right: Option<&Working>,
) -> Result<Option<(String, DistanceReview)>, DataError> {
    use SpatialOperation::*;
    let (method, unit) = match &spec.operation {
        Buffer { settings } => (MeasurementMethod::Planar, settings.unit),
        Measure { method, unit }
        | NearestJoin { method, unit, .. }
        | Nearest { method, unit, .. } => (*method, *unit),
        _ => return Ok(None),
    };
    if !(1..=MAX_FEATURES).contains(&left.count) {
        return Err(invalid(
            "Choose 1–256 primary features for measurement or buffering",
        ));
    }
    let projection =
        if method == MeasurementMethod::Planar && !matches!(spec.operation, Measure { .. }) {
            Some(projected(spec, source_crs, left, right)?)
        } else {
            None
        };
    let mut review = DistanceReview {
        source_snapshot: stage.snapshot.fingerprint.clone(),
        method,
        unit,
        projection,
        max_chord_error: None,
        collapsed_keys: vec![],
        unmatched: 0,
        tied: 0,
        samples: vec![],
    };
    let sql = match &spec.operation {
        Buffer { settings } => buffer(stage, left, settings, &mut review)?,
        Measure { .. } => measure(stage, left, source_crs, spec, &mut review)?,
        NearestJoin { maximum, .. } | Nearest { maximum, .. } => nearest(
            stage,
            left,
            right.ok_or_else(|| invalid("Nearest requires two layers"))?,
            *maximum,
            &spec.operation,
            &mut review,
        )?,
        _ => unreachable!(),
    };
    Ok(Some((sql, review)))
}
