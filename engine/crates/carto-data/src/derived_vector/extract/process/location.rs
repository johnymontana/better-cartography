//! Indexed predicate joins. Build one keyed match relation for both the
//! cardinality preview and the final result. No implicit first match.
use super::*;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NullSummary {
    pub field: String,
    /// Null values among matched pairs, excluding unmatched primaries.
    pub excluded: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LocationReview {
    pub pairs: u64,
    pub matched: u64,
    pub multiple: u64,
    pub unmatched: u64,
    pub unused_secondary: u64,
    pub nulls: Vec<NullSummary>,
    /// Stable primary keys in ascending text order.
    pub selected_keys: Vec<String>,
    /// Corresponding table row IDs only for the exact inspected revision.
    pub selected_row_ids: Vec<i64>,
}

fn predicate_sql(predicate: SpatialPredicate) -> &'static str {
    use SpatialPredicate::*;
    match predicate {
        Intersects => "ST_Intersects",
        Within => "ST_Within",
        CoveredBy => "ST_CoveredBy",
        Contains => "ST_Contains",
        Covers => "ST_Covers",
        Touches => "ST_Touches",
        Overlaps => "ST_Overlaps",
        Crosses => "ST_Crosses",
        Equals => "ST_Equals",
    }
}

fn counts(
    stage: &Stage<'_>,
    pairs: &str,
    left: &Working,
    right: &Working,
) -> Result<LocationReview, DataError> {
    let db = stage.db;
    let (total, used): (u64, u64) = db.conn().query_row(
        &format!(
            "SELECT system.main.count(*),system.main.count(DISTINCT secondary_id) FROM {pairs}"
        ),
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let mut review = LocationReview {
        pairs: total,
        matched: 0,
        multiple: 0,
        unmatched: left.count,
        unused_secondary: right.count - used,
        nulls: vec![],
        selected_keys: vec![],
        selected_row_ids: vec![],
    };
    let mut stmt = db.conn().prepare(&format!(
        "SELECT a.bc_feature,a.bc_source_rowid,system.main.count(*)
        FROM {} a JOIN {pairs} m ON m.primary_id=a.bc_feature
        GROUP BY a.bc_feature,a.bc_source_rowid ORDER BY a.bc_feature",
        left.table
    ))?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        review.matched += 1;
        review.unmatched -= 1;
        review.multiple += u64::from(row.get::<_, u64>(2)? > 1);
        review.selected_keys.push(row.get(0)?);
        review.selected_row_ids.push(row.get(1)?);
    }
    Ok(review)
}

fn excluded(
    stage: &Stage<'_>,
    pairs: &str,
    right: &Working,
    aggregates: &[Aggregate],
) -> Result<Vec<NullSummary>, DataError> {
    let fields: BTreeSet<_> = aggregates.iter().filter_map(|a| a.field.as_ref()).collect();
    let mut nulls = Vec::new();
    for field in fields {
        let key = quote_ident(field);
        let value = &column(&right.fields, field)?.data_type;
        let finite = if numeric(value) {
            format!("NOT system.main.isfinite(b.{key}::DOUBLE)")
        } else {
            "false".into()
        };
        let (excluded,bad):(u64,u64)=stage.db.conn().query_row(&format!(
            "SELECT system.main.count(*) FILTER(WHERE b.{key} IS NULL),system.main.count(*) FILTER(WHERE {finite})
            FROM {pairs} p JOIN {} b ON b.bc_feature=p.secondary_id",right.table
        ),[],|r|Ok((r.get(0)?,r.get(1)?)))?;
        if bad != 0 {
            return Err(invalid(format!(
                "Remove nonfinite values from {field} before summarizing."
            )));
        }
        nulls.push(NullSummary {
            field: field.clone(),
            excluded,
        });
    }
    Ok(nulls)
}

pub(super) fn prepare(
    stage: &Stage<'_>,
    left: &Working,
    right: &Working,
    predicate: SpatialPredicate,
    output: &LocationOutput,
) -> Result<(String, LocationReview), DataError> {
    let pairs = quote_ident(&format!("{}_pairs", stage.target));
    let a = &left.table;
    let b = &right.table;
    // A single constant spatial predicate lets DuckDB build a SPATIAL_JOIN
    // index. Store just the two validated keys, never a cartesian payload.
    stage.db.conn().execute_batch(
        &format!(
        "CREATE TEMP TABLE {pairs} AS SELECT a.bc_feature AS primary_id,b.bc_feature AS secondary_id
        FROM {a} a JOIN {b} b ON system.main.{}(a.bc_shape,b.bc_shape)",predicate_sql(predicate)),
    )?;
    let mut review = counts(stage, &pairs, left, right)?;
    let columns = attrs(&left.fields, "a");
    let keep = match output {
        LocationOutput::Extract => false,
        LocationOutput::OneToMany { keep_unmatched, .. }
        | LocationOutput::Summary { keep_unmatched, .. } => *keep_unmatched,
    };
    let join = if keep { "LEFT JOIN" } else { "JOIN" };
    if let LocationOutput::OneToMany { prefix, .. } = output {
        let extra = prefixed(left, right, prefix)?;
        if review.pairs + if keep { review.unmatched } else { 0 } > MAX_INPUT {
            return Err(invalid(
                "The one-to-many join would exceed 4,096 rows. Reduce the selection or summarize matches.",
            ));
        }
        let sql=format!("SELECT {SINGLE_LEFT} AS bc_left_ids,
            CASE WHEN b.bc_feature IS NULL THEN '[]' ELSE {SINGLE_RIGHT} END AS bc_right_ids,
            a.bc_shape AS bc_result,system.main.count(b.bc_feature) OVER(PARTITION BY a.bc_feature) AS bc_match_count
            {columns}{extra} FROM {a} a {join} {pairs} p ON p.primary_id=a.bc_feature
            LEFT JOIN {b} b ON b.bc_feature=p.secondary_id");
        return Ok((sql, review));
    }
    let aggregates = match output {
        LocationOutput::Summary { aggregates, .. } => aggregates.as_slice(),
        _ => &[],
    };
    let mut names = primary_names(left);
    let values = reductions(&right.fields, &mut names, "b", aggregates)?;
    review.nulls = excluded(stage, &pairs, right, aggregates)?;
    let extra: String = aggregates
        .iter()
        .map(|agg| format!(",m.{}", quote_ident(&agg.output)))
        .collect();
    // Left grouping gives count zero and NULL sum/min/max/mean without
    // conflating a missing row with an actual secondary whose field is NULL.
    let sql = format!(
        "WITH matched AS (
        SELECT a.bc_feature AS bc_key,system.main.count(b.bc_feature) AS bc_match_count,
        coalesce(system.main.to_json(system.main.list(b.bc_feature ORDER BY b.bc_feature)
          FILTER (WHERE b.bc_feature IS NOT NULL))::VARCHAR,'[]') AS bc_right_ids
        {values} FROM {a} a {join} {pairs} p ON p.primary_id=a.bc_feature
        LEFT JOIN {b} b ON b.bc_feature=p.secondary_id GROUP BY a.bc_feature)
        SELECT {SINGLE_LEFT} AS bc_left_ids,m.bc_right_ids,a.bc_shape AS bc_result,m.bc_match_count
        {columns}{extra} FROM {a} a JOIN matched m ON m.bc_key=a.bc_feature"
    );
    Ok((sql, review))
}
