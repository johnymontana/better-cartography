//! Bounded spatial operators on two captured database inputs. Working tables
//! are connection-local, typed in the requested coordinate system and indexed.
//! Only the immutable output table survives the owning worker connection.
pub mod distance;
pub mod location;
use super::*;
use carto_core::Crs;
use carto_core::derived::process::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

const MAX_INPUT: u64 = 4096;
const MAX_PAIRS: u64 = 100_000;
const MAX_VERTICES: u64 = 100_000;

pub struct ProcessSources<'a> {
    pub spec: &'a SpatialProcess,
    pub primary_crs: String,
    pub other: Option<(ExtractInput, String)>,
}

pub struct Stage<'a> {
    pub db: &'a Database,
    pub input: &'a ExtractInput,
    pub snapshot: &'a ExtractSnapshot,
    pub filter: &'a str,
    pub target: &'a str,
    pub control: &'a TerrainReadControl,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SpatialReview {
    pub left_rows: u64,
    pub dimension: Option<i32>,
    pub right_rows: u64,
    pub fields: Vec<DerivedColumn>,
    pub empty_omitted: u64,
    pub warnings: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub distance: Option<distance::DistanceReview>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub location: Option<location::LocationReview>,
}

#[derive(Clone)]
pub struct ProcessComparison {
    pub other: Option<ExtractSnapshot>,
    pub review: SpatialReview,
}

struct Working {
    table: String,
    count: u64,
    dimension: Option<i32>,
    fields: Vec<DerivedColumn>,
    bytes: u64,
    coverage: Option<carto_core::Bbox>,
}

fn numeric(data: &str) -> bool {
    (key_type(data) && data != "VARCHAR")
        || matches!(data, "DOUBLE" | "FLOAT")
        || data.starts_with("DECIMAL(")
}

fn column<'a>(fields: &'a [DerivedColumn], name: &str) -> Result<&'a DerivedColumn, DataError> {
    fields
        .iter()
        .find(|field| field.name == name)
        .ok_or_else(|| invalid(format!("Missing attribute {name}")))
}

fn condition(fields: &[DerivedColumn], filter: &FieldFilter) -> Result<String, DataError> {
    use Comparison::*;
    let field = column(fields, &filter.field)?;
    let col = quote_ident(&field.name);
    let value = filter.value.as_deref().unwrap_or_default();
    let text = quote_literal(value);
    Ok(match filter.comparison {
        IsNull => format!("{col} IS NULL"),
        IsNotNull => format!("{col} IS NOT NULL"),
        Equal => format!("CAST({col} AS VARCHAR) = {text}"),
        NotEqual => format!("CAST({col} AS VARCHAR) <> {text}"),
        comparison => {
            if !numeric(&field.data_type) || !value.parse::<f64>().is_ok_and(f64::is_finite) {
                return Err(invalid(
                    "Ordered filters require a numeric column and finite value",
                ));
            }
            let op = match comparison {
                Less => "<",
                AtMost => "<=",
                Greater => ">",
                AtLeast => ">=",
                _ => unreachable!(),
            };
            format!("{col} {op} CAST({text} AS DOUBLE)")
        }
    })
}

pub fn validate_crs(spec: &SpatialProcess) -> Result<(), DataError> {
    crate::measurement::validate_processing_crs(&spec.crs().to_auth_string())
        .map_err(|e| invalid(e.to_string()))
}

fn metadata(
    db: &Database,
    table: &str,
    geom: &str,
    filter: &str,
) -> Result<(u64, Option<i32>), DataError> {
    let query=format!(
        "WITH items AS (SELECT {geom} AS g FROM {table} {filter})
         SELECT system.main.count(*), system.main.min(system.main.ST_Dimension(g))::INTEGER,
           system.main.max(system.main.ST_Dimension(g))::INTEGER,
           coalesce(system.main.sum(system.main.ST_NPoints(g)),0)::UBIGINT,
           system.main.count(*) FILTER(WHERE g IS NULL OR system.main.ST_IsEmpty(g)
             OR system.main.ST_HasZ(g) OR system.main.ST_HasM(g)
             OR system.main.ST_GeometryType(g)::VARCHAR NOT IN ('POINT','MULTIPOINT','LINESTRING','MULTILINESTRING','POLYGON','MULTIPOLYGON'))
         FROM items"
    );
    let (rows, low, high, vertices, bad): (u64, Option<i32>, Option<i32>, u64, u64) =
        db.conn().query_row(&query, [], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
        })?;
    if rows > MAX_INPUT || vertices > MAX_VERTICES {
        return Err(invalid(
            "Use at most 4,096 features and 100,000 vertices per working layer",
        ));
    }
    if bad != 0 || low != high {
        return Err(invalid(
            "Each input must be one family of nonempty 2D points, lines or polygons",
        ));
    }
    let bad:u64=db.conn().query_row(&format!("SELECT system.main.count(*) FROM (SELECT {geom} AS g FROM {table} {filter}) WHERE NOT system.main.ST_IsValid(g)"),[],|r|r.get(0))?;
    if bad != 0 {
        return Err(invalid(format!(
            "{bad} invalid features. Check geometry and review a repair before processing."
        )));
    }
    Ok((rows, low))
}

fn attrs(fields: &[DerivedColumn], alias: &str) -> String {
    fields
        .iter()
        .map(|f| format!(", {alias}.{}", quote_ident(&f.name)))
        .collect()
}

fn snap(expr: String, spec: &SpatialProcess) -> String {
    match spec.decimal_places {
        None => expr,
        Some(n) => format!("system.main.ST_ReducePrecision({expr}, 1e-{n})"),
    }
}

struct Input<'a> {
    source: &'a ExtractInput,
    snapshot: &'a ExtractSnapshot,
    crs: &'a str,
}

fn working(
    stage: &Stage<'_>,
    spec: &SpatialProcess,
    input: Input<'_>,
    left: bool,
) -> Result<Working, DataError> {
    let db = stage.db;
    let Input {
        source,
        snapshot,
        crs,
    } = input;
    let fields: Vec<_> = snapshot
        .columns
        .iter()
        .filter(|c| c.name != source.geometry)
        .cloned()
        .collect();
    for field in &fields {
        if field.name.to_ascii_lowercase().starts_with("bc_") {
            return Err(invalid(format!(
                "{} collides with the reserved bc_ output fields. Rename the attribute first.",
                field.name
            )));
        }
    }
    let geom = quote_ident(&source.geometry);
    let qualified = source.estimate(db)?.qualified;
    let mut filter = if left {
        stage.filter.to_owned()
    } else {
        String::new()
    };
    if left && let SpatialOperation::Extract { filter: Some(f) } = &spec.operation {
        filter.push_str(if filter.is_empty() {
            " WHERE "
        } else {
            " AND "
        });
        filter.push_str(&condition(&fields, f)?);
    }
    let (count, dimension) = metadata(db, &qualified, &geom, &filter)?;
    let Crs::Epsg { code } = Crs::parse_auth_string(crs) else {
        return Err(invalid(
            "Choose an input with a declared EPSG coordinate system",
        ));
    };
    let coverage = distance::validate_extent(db, spec, &qualified, &geom, &filter, crs, count)?;
    let target = spec.processing_epsg;
    let projected = if code == target {
        geom
    } else {
        format!("system.main.ST_Transform({geom}, 'EPSG:{code}', 'EPSG:{target}', always_xy:=true)")
    };
    let shape = snap(projected, spec);
    let side = if left { "primary" } else { "secondary" };
    let table = quote_ident(&format!("{}_{}", stage.target, side));
    let index = quote_ident(&format!("{}_{}_index", stage.target, side));
    let key = source.key_expr();
    let columns = attrs(&fields, "src");
    db.conn().execute_batch(&format!(
        "CREATE TEMP TABLE {table} AS SELECT {key} AS bc_feature,src.rowid AS bc_source_rowid,
         {shape}::GEOMETRY('EPSG:{target}') AS bc_shape {columns}
         FROM {qualified} src {filter} ORDER BY {key};
         CREATE INDEX {index} ON {table} USING RTREE (bc_shape)"
    ))?;
    let actual = metadata(db, &table, "bc_shape", "")?;
    if actual != (count, dimension) {
        return Err(invalid(
            "The chosen precision or projection collapsed an input feature",
        ));
    }
    Ok(Working {
        table,
        count,
        dimension,
        fields,
        bytes: snapshot.bytes,
        coverage,
    })
}

fn unique(names: &mut BTreeSet<String>, name: &str) -> Result<(), DataError> {
    let lower = name.to_ascii_lowercase();
    if name.is_empty()
        || name.len() > 256
        || lower.starts_with("bc_")
        || lower == "rowid"
        || !names.insert(lower)
    {
        return Err(invalid(format!(
            "Output field collision or reserved name: {name}. Rename the field or change the prefix."
        )));
    }
    Ok(())
}

fn primary_names(left: &Working) -> BTreeSet<String> {
    left.fields
        .iter()
        .map(|f| f.name.to_ascii_lowercase())
        .collect()
}

fn prefixed(left: &Working, right: &Working, prefix: &str) -> Result<String, DataError> {
    let mut names = primary_names(left);
    let mut extra = String::new();
    for f in &right.fields {
        let name = format!("{prefix}{}", f.name);
        unique(&mut names, &name)?;
        extra.push_str(&format!(
            ", b.{} AS {}",
            quote_ident(&f.name),
            quote_ident(&name)
        ));
    }
    Ok(extra)
}

fn reductions(
    fields: &[DerivedColumn],
    named: &mut BTreeSet<String>,
    alias: &str,
    aggregates: &[Aggregate],
) -> Result<String, DataError> {
    let mut sql = String::new();
    for a in aggregates {
        unique(named, &a.output)?;
        let value = if let Some(field) = &a.field {
            let attr = column(fields, field)?;
            if a.function != Reduction::Count && !numeric(&attr.data_type) {
                return Err(invalid(format!("{field} is not numeric")));
            }
            format!("{alias}.{}", quote_ident(field))
        } else {
            format!("{alias}.bc_feature")
        };
        let expression = match a.function {
            Reduction::Count => format!("system.main.count({value})"),
            Reduction::Min => format!("system.main.min({value})"),
            Reduction::Max => format!("system.main.max({value})"),
            Reduction::Mean => {
                format!("system.main.avg({value}::DOUBLE ORDER BY {alias}.bc_feature)")
            }
            Reduction::Sum => {
                format!("system.main.sum({value}::DOUBLE ORDER BY {alias}.bc_feature)")
            }
        };
        sql.push_str(&format!(", {expression} AS {}", quote_ident(&a.output)));
    }
    Ok(sql)
}

const SINGLE_LEFT: &str = "system.main.to_json([a.bc_feature])::VARCHAR";
const SINGLE_RIGHT: &str = "system.main.to_json([b.bc_feature])::VARCHAR";
const MEMBER_KEYS: &str =
    "system.main.to_json(system.main.list(a.bc_feature ORDER BY a.bc_feature))::VARCHAR";

fn dissolve(
    left: &Working,
    groups: &[String],
    aggregates: &[Aggregate],
) -> Result<String, DataError> {
    let mut names = BTreeSet::new();
    let mut grouping = Vec::new();
    for name in groups {
        unique(&mut names, name)?;
        column(&left.fields, name)?;
        grouping.push(format!("a.{}", quote_ident(name)));
    }
    let group = grouping.join(", ");
    let fields = if group.is_empty() {
        String::new()
    } else {
        format!(", {group}")
    };
    let by = if group.is_empty() {
        String::new()
    } else {
        format!("GROUP BY {group}")
    };
    let values = reductions(&left.fields, &mut names, "a", aggregates)?;
    Ok(format!(
        "SELECT {MEMBER_KEYS} AS bc_left_ids, '[]' AS bc_right_ids,
        system.main.ST_Union_Agg(a.bc_shape ORDER BY a.bc_feature) AS bc_result {fields}{values}
        FROM {} a {by} HAVING system.main.count(*)>0",
        left.table
    ))
}

fn query(
    spec: &SpatialProcess,
    left: &Working,
    right: Option<&Working>,
) -> Result<String, DataError> {
    use SpatialOperation::*;
    let a = &left.table;
    let columns = attrs(&left.fields, "a");
    let extract = format!(
        "SELECT {SINGLE_LEFT} AS bc_left_ids, '[]' AS bc_right_ids, a.bc_shape AS bc_result {columns} FROM {a} a"
    );
    match &spec.operation {
        Extract { .. } => return Ok(extract),
        Dissolve {
            group_by,
            aggregates,
        } => return dissolve(left, group_by, aggregates),
        _ => {}
    }
    let right = right.ok_or_else(|| invalid("A second layer is required"))?;
    let b = &right.table;
    if matches!(spec.operation, Merge { .. }) {
        if left.fields.len() != right.fields.len()
            || left.fields.iter().any(|f| !right.fields.contains(f))
            || (left.dimension.is_some()
                && right.dimension.is_some()
                && left.dimension != right.dimension)
        {
            return Err(invalid(
                "Merge needs the same geometry family and identical attribute names and types",
            ));
        }
        let other = attrs(&left.fields, "b");
        return Ok(format!(
            "{extract} UNION ALL SELECT '[]', {SINGLE_RIGHT}, b.bc_shape {other} FROM {b} b"
        ));
    }
    if right.dimension.is_some_and(|d| d != 2) {
        return Err(invalid("Use polygons for the overlay mask"));
    }
    let dimension = left.dimension.unwrap_or(2) + 1;
    let pairs = "system.main.ST_Intersects(a.bc_shape,b.bc_shape)";
    if let Intersect { prefix, .. } = &spec.operation {
        let extra = prefixed(left, right, prefix)?;
        return Ok(format!("SELECT {SINGLE_LEFT} AS bc_left_ids,{SINGLE_RIGHT} AS bc_right_ids,
            system.main.ST_CollectionExtract(system.main.ST_Intersection(a.bc_shape,b.bc_shape),{dimension}) AS bc_result
            {columns}{extra} FROM {a} a JOIN {b} b ON {pairs}"));
    }
    let op = match spec.operation {
        Clip { .. } => "system.main.ST_Intersection(a.bc_shape,m.mask)",
        Difference { .. } => {
            "CASE WHEN m.mask IS NULL THEN a.bc_shape ELSE system.main.ST_Difference(a.bc_shape,m.mask) END"
        }
        _ => return Err(invalid("Unsupported overlay operation")),
    };
    Ok(format!(
        "WITH masks AS (
        SELECT a.bc_feature AS k,system.main.ST_Union_Agg(b.bc_shape ORDER BY b.bc_feature) AS mask,
        system.main.to_json(system.main.list(b.bc_feature ORDER BY b.bc_feature))::VARCHAR AS ids
        FROM {a} a JOIN {b} b ON {pairs} GROUP BY a.bc_feature)
        SELECT {SINGLE_LEFT} AS bc_left_ids,coalesce(m.ids,'[]') AS bc_right_ids,
        system.main.ST_CollectionExtract({op},{dimension}) AS bc_result {columns}
        FROM {a} a LEFT JOIN masks m ON m.k=a.bc_feature"
    ))
}

pub(super) fn materialize(
    stage: Stage<'_>,
    sources: ProcessSources<'_>,
) -> Result<ProcessComparison, DataError> {
    let db = stage.db;
    let spec = sources.spec;
    validate_crs(spec)?;
    let left = working(
        &stage,
        spec,
        Input {
            source: stage.input,
            snapshot: stage.snapshot,
            crs: &sources.primary_crs,
        },
        true,
    )?;
    let cancelled = || {
        stage
            .control
            .check_cancelled()
            .map_err(|_| invalid("cancelled"))
    };
    cancelled()?;
    let mut other = None;
    let right = if let Some((source, crs)) = sources.other {
        let snapshot = source.snapshot(db, stage.control)?;
        let working = working(
            &stage,
            spec,
            Input {
                source: &source,
                snapshot: &snapshot,
                crs: &crs,
            },
            false,
        )?;
        other = Some(snapshot);
        Some(working)
    } else {
        None
    };
    let right_rows = right.as_ref().map_or(0, |r| r.count);
    if let Some(r) = &right
        && !matches!(spec.operation, SpatialOperation::Merge { .. })
        && (left.count * r.count > MAX_PAIRS
            || left.bytes * r.count + r.bytes * left.count > MAX_DERIVED_BYTES)
    {
        return Err(invalid(
            "The spatial pairing exceeds 100,000 candidates or the 64 MiB working budget. Select a smaller area.",
        ));
    }
    let (sql, distance, location) = if let SpatialOperation::ByLocation {
        predicate, output, ..
    } = &spec.operation
    {
        let right = right
            .as_ref()
            .ok_or_else(|| invalid("Choose a second layer for a spatial join"))?;
        let (sql, review) = location::prepare(&stage, &left, right, *predicate, output)?;
        (sql, None, Some(review))
    } else if let Some((sql, review)) =
        distance::prepare(&stage, spec, &sources.primary_crs, &left, right.as_ref())?
    {
        (sql, Some(review), None)
    } else {
        (query(spec, &left, right.as_ref())?, None, None)
    };
    let raw = quote_ident(&format!("{}_computed", stage.target));
    let target = quote_ident(stage.target);
    let epsg = spec.processing_epsg;
    let shape = snap("bc_result".into(), spec);
    let pair = matches!(
        spec.operation,
        SpatialOperation::ByLocation {
            output: LocationOutput::OneToMany { .. },
            ..
        } | SpatialOperation::Merge { .. }
            | SpatialOperation::Intersect { .. }
    );
    let identity = if pair {
        "system.main.to_json([bc_left_ids,bc_right_ids])::VARCHAR"
    } else {
        "bc_left_ids"
    };
    cancelled()?;
    db.conn().execute_batch(&format!(
        "CREATE TEMP TABLE {raw} AS SELECT system.main.sha256({identity}) AS bc_id, * EXCLUDE(bc_result),
         {shape}::GEOMETRY('EPSG:{epsg}') AS bc_geometry FROM ({sql})"
    ))?;
    let mut empty_omitted:u64=db.conn().query_row(&format!(
        "SELECT system.main.count(*) FROM {raw} WHERE bc_geometry IS NULL OR system.main.ST_IsEmpty(bc_geometry)"
    ),[],|r|r.get(0))?;
    cancelled()?;
    db.conn().execute_batch(&format!(
        "CREATE TABLE {target} AS SELECT CAST('0x' || system.main.left(system.main.sha256(bc_id),13) AS BIGINT) AS rowid, *
         FROM {raw} WHERE bc_geometry IS NOT NULL AND NOT system.main.ST_IsEmpty(bc_geometry) ORDER BY bc_id"
    ))?;
    let (_, dimension) = metadata(db, &target, RESULT_GEOMETRY, "")?;
    let mut warnings=vec!["Geometry stays multipart. Empty results and contacts below the primary geometry dimension are omitted.".into()];
    if matches!(spec.operation, SpatialOperation::Dissolve { .. }) {
        warnings.push("Null grouping values form one group per combination. Aggregates skip nulls. Sum and mean use ordered double precision.".into());
    }
    if let Some(match_review) = &location {
        warnings.push(format!("{} primary rows matched multiple features. Only matched non-null field values contribute to summaries.",match_review.multiple));
    }
    if matches!(spec.operation, SpatialOperation::NearestJoin { .. }) {
        warnings.push("For equal nearest distances the first key in ascending text order supplies the attributes. All tied keys remain in bc_right_ids.".into());
    }
    if let Some(details) = &distance {
        empty_omitted += details.collapsed_keys.len() as u64;
        warnings.push("Measurements use original horizontal coordinates. Display offsets, scale and generalization are ignored.".into());
        if details.max_chord_error.is_some() {
            warnings.push("Planar buffer approximation excludes projection distortion. Flat caps produce empty buffers for points.".into());
        }
    }
    Ok(ProcessComparison {
        other,
        review: SpatialReview {
            dimension: if matches!(spec.operation, SpatialOperation::Buffer { .. }) {
                Some(2)
            } else {
                dimension.or(left.dimension)
            },
            distance,
            location,
            left_rows: left.count,
            right_rows,
            fields: vec![],
            empty_omitted,
            warnings,
        },
    })
}
