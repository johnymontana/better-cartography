//! Add measurements inside the private keyed generation transaction.
//! Read stored POINT coordinates directly, never label or screen positions.
use super::*;
use crate::raster_preparation::sampling::sample_points;
use carto_core::{
    Crs,
    raster_sampling::{MAX_SAMPLE_ROWS, MissingSample, SampleOptions, SampleRecipe},
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::path::Path;

pub struct SampleSources<'a> {
    pub options: &'a SampleOptions,
    pub path: &'a Path,
    pub point_crs: Crs,
    pub raster_sha256: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SampleRow {
    pub key: String,
    pub value: Option<f64>,
    pub valid: bool,
    pub reason: Option<MissingSample>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SampleReview {
    pub recipe: SampleRecipe,
    pub rows: Vec<SampleRow>,
    pub valid: u64,
}

pub(super) fn materialize(
    db: &Database,
    input: &ExtractInput,
    table: &str,
    filter: &str,
    sources: SampleSources<'_>,
    control: &TerrainReadControl,
) -> Result<SampleReview, DataError> {
    let SampleSources {
        options,
        path,
        point_crs,
        raster_sha256,
    } = sources;
    let plan = input.plan(db, false)?;
    let source = plan.qualified;
    if plan.columns.len() + 3 > MAX_DERIVED_COLUMNS {
        return Err(invalid(
            "Reserve three output fields within the 128-column limit",
        ));
    }
    let fields = options.fields(&plan.columns).map_err(invalid)?;
    let target = quote_ident(table);
    let geometry = quote_ident(&input.geometry);
    let key = input.key_expr();
    let id = input.id_expr();
    let mut keys = vec![];
    let mut coordinates = vec![];
    {
        let mut query=db.conn().prepare(&format!(
            "SELECT {id}, {key}, system.main.ST_GeometryType({geometry})::VARCHAR,
             CASE WHEN system.main.ST_GeometryType({geometry})::VARCHAR='POINT' AND NOT system.main.ST_IsEmpty({geometry}) THEN system.main.ST_X({geometry}) END,
             CASE WHEN system.main.ST_GeometryType({geometry})::VARCHAR='POINT' AND NOT system.main.ST_IsEmpty({geometry}) THEN system.main.ST_Y({geometry}) END
             FROM {source} {filter} ORDER BY {key} LIMIT 4097"))?;
        let mut rows = query.query([])?;
        while let Some(row) = rows.next()? {
            control
                .check_cancelled()
                .map_err(|_| invalid("cancelled"))?;
            let kind: Option<String> = row.get(2)?;
            if kind.as_deref().is_some_and(|kind| kind != "POINT") {
                return Err(invalid(
                    "Raster sampling requires point geometries, one per stable key",
                ));
            }
            let x: Option<f64> = row.get(3)?;
            let y: Option<f64> = row.get(4)?;
            coordinates.push(x.zip(y).map(|(x, y)| [x, y]));
            keys.push((row.get::<_, i64>(0)?, row.get::<_, String>(1)?));
        }
    }
    if keys.is_empty() || keys.len() > MAX_SAMPLE_ROWS {
        return Err(invalid(
            "Choose 1 to 4096 keyed point features for sampling",
        ));
    }
    let readings = sample_points(path, options, &point_crs, &coordinates, control)?;
    let stage = format!("{table}_measurements");
    let staged = quote_ident(&stage);
    db.conn().execute_batch(&format!("CREATE TEMP TABLE {staged}(entry BIGINT, measurement DOUBLE, present BOOLEAN, reason VARCHAR)"))?;
    let mut rows = Vec::with_capacity(keys.len());
    let mut valid = 0;
    {
        let mut writer = db.conn().appender(&stage)?;
        for ((id, key), reading) in keys.into_iter().zip(readings.values) {
            control
                .check_cancelled()
                .map_err(|_| invalid("cancelled"))?;
            let sample = SampleRow {
                key,
                value: reading.ok(),
                valid: reading.is_ok(),
                reason: reading.err(),
            };
            valid += u64::from(sample.valid);
            writer.append_row(duckdb::params![
                id,
                sample.value,
                sample.valid,
                sample.reason.map(MissingSample::code)
            ])?;
            rows.push(sample);
        }
        writer.flush()?;
    }
    let [value, flag, reason] = fields.each_ref().map(|name| quote_ident(name));
    db.conn().execute_batch(&format!(
        "CREATE TABLE {target} AS SELECT p.*, m.measurement AS {value},m.present AS {flag},m.reason AS {reason}
         FROM (SELECT {id} AS rowid,* FROM {source} {filter}) p
         LEFT JOIN {staged} m ON p.rowid=m.entry ORDER BY p.rowid;
         DROP TABLE {staged};"
    ))?;
    let missing: u64 = db.conn().query_row(
        &format!("SELECT system.main.count(*) FROM {target} WHERE {flag} IS NULL"),
        [],
        |r| r.get(0),
    )?;
    if missing != 0 {
        return Err(invalid("A sampled feature lost its stable identity"));
    }
    Ok(SampleReview {
        recipe: SampleRecipe {
            options: options.clone(),
            input: readings.input,
            raster_sha256,
            operation: readings.operation,
            fields,
        },
        rows,
        valid,
    })
}
