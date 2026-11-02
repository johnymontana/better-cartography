//! Stage scalar observations before indexing the output. The authoritative SQL
//! geometries (including original Z/M) are copied unchanged; only XY reaches PROJ.
use super::*;
use crate::raster_samples::PointRaster;
use carto_core::raster_samples::{PointValue, SampleCounts, SampleFields};

pub struct SampleStage<'a> {
    pub raster: &'a mut PointRaster,
    pub fields: &'a SampleFields,
}

pub(super) struct Columns {
    pub fields: Vec<DerivedField>,
    pub join: String,
    pub projection: String,
    pub counts: SampleCounts,
}
pub(super) fn stage_samples(
    db: &Database,
    input: &str,
    geometry: &str,
    key: &str,
    estimate: &ExtractEstimate,
    stage: SampleStage<'_>,
    control: &TerrainReadControl,
) -> Result<Columns, DataError> {
    let names = stage.fields.resolve(&estimate.fields).map_err(invalid)?;
    let [value, valid, reason] = names.each_ref().map(|n| quote_ident(n));
    let fields = names
        .into_iter()
        .zip(["DOUBLE", "BOOLEAN", "VARCHAR"])
        .map(|(name, t)| DerivedField {
            name,
            data_type: t.into(),
        })
        .collect();
    let geom = quote_ident(geometry);
    // NULL and POINT EMPTY are meaningful missing observations, not errors.
    let non_points: bool = db.conn().query_row(&format!("SELECT EXISTS(SELECT 1 FROM {input} WHERE {geom} IS NOT NULL AND system.main.ST_GeometryType({geom})::VARCHAR <> 'POINT')"), [], |r|r.get(0))?;
    if non_points {
        return Err(invalid(
            "Select a point layer. Split lines, multipoints and collections into authoritative point features first.",
        ));
    }
    db.conn().execute_batch("CREATE TEMP TABLE __carto_point_samples(k VARCHAR PRIMARY KEY,v DOUBLE,ok BOOLEAN NOT NULL,reason VARCHAR)")?;
    let key = quote_ident(key);
    // Newly inserted rows have transaction-local DuckDB rowids. Use a compact
    // private ordinal to stream bounded ranges without assuming physical IDs.
    db.conn().execute_batch(&format!("CREATE TEMP TABLE __carto_point_xy AS SELECT row_number() OVER ()-1 AS sequence, {key}::VARCHAR AS k, CASE WHEN NOT system.main.ST_IsEmpty({geom}) THEN system.main.ST_X({geom}) END AS x, CASE WHEN NOT system.main.ST_IsEmpty({geom}) THEN system.main.ST_Y({geom}) END AS y FROM {input}"))?;
    let mut read = db
        .conn()
        .prepare("SELECT k,x,y FROM temp.main.__carto_point_xy WHERE sequence>=? AND sequence<?")?;
    let mut counts = SampleCounts::default();
    for start in (0..estimate.input_rows).step_by(1024) {
        check(control)?;
        let mut rows = read.query(duckdb::params![start, start + 1024])?;
        let mut write =
            db.conn()
                .appender_to_catalog_and_db("__carto_point_samples", "temp", "main")?;
        while let Some(row) = rows.next()? {
            let k: String = row.get(0)?;
            let x: Option<f64> = row.get(1)?;
            let y: Option<f64> = row.get(2)?;
            let sample = stage.raster.sample(x.zip(y).map(|(x, y)| [x, y]))?;
            counts.observe(sample);
            let (v, why) = match sample {
                PointValue::Valid { value } => (Some(value), None),
                PointValue::Missing { reason } => (None, Some(reason.field_value())),
            };
            write.append_row(duckdb::params![k, v, v.is_some(), why])?;
        }
        write.flush()?;
    }
    stage.raster.check_source()?;
    Ok(Columns {
        fields,
        join: format!(
            " JOIN temp.main.__carto_point_samples samples ON samples.k=src.{key}::VARCHAR"
        ),
        projection: format!(
            ",samples.v AS {value},samples.ok AS {valid},samples.reason AS {reason}"
        ),
        counts,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use carto_core::{
        Crs,
        raster_preparation::{RasterAlphaPolicy, RasterInterpolation, RasterValueMode},
        raster_samples::{PointSampling, SampleFieldCollision, SampleMissing},
        terrain::VerticalReference,
    };

    #[test]
    fn point_sampling_materializes_source_xyz_and_nulls_without_overwriting_colliding_fields() {
        let dir = tempfile::tempdir().unwrap();
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../testdata/catalog-fixtures/raster/dem-nodata.tif");
        let c = TerrainReadControl::new(96 << 20).unwrap();
        let mut r = PointRaster::open(
            &src,
            dir.path(),
            &Crs::WGS84,
            PointSampling {
                band: 1,
                method: RasterInterpolation::Nearest,
                values: RasterValueMode::PreserveRaw,
                alpha: RasterAlphaPolicy::Separate,
            },
            VerticalReference::Unknown,
            &c,
        )
        .unwrap();
        let db = Database::open_in_memory().unwrap();
        db.conn().execute_batch("CREATE TABLE trail(station VARCHAR, DEM_VALUE VARCHAR,geom GEOMETRY('EPSG:4326')); INSERT INTO trail VALUES ('C','untouched',ST_GeomFromText('POINT Z (10.025 50.025 4777)')),('A',NULL,ST_GeomFromText('POINT Z (10.015 50.035 6099)')),('B','a',ST_GeomFromText('POINT Z (-106 48 41)'))").unwrap();
        let stage =
            |db: &Database, r: &mut PointRaster, collision, run, previous_edges: Option<&str>| {
                let op = DerivedOperation::ExtractByKeyV1 {
                    key_column: "station".into(),
                    selection: DerivedSelection::All,
                };
                let spec = ExtractSpec {
                    table: "trail",
                    geometry: "geom",
                    crs: "EPSG:4326",
                    operation: &op,
                    run_id: run,
                    previous_edges,
                    label_ids: &Default::default(),
                    override_keys: &Default::default(),
                    override_column: None,
                };
                let fields = SampleFields {
                    prefix: "dem".into(),
                    collision,
                };
                prepare_sampled_points(
                    db.try_clone().unwrap(),
                    spec,
                    &c,
                    SampleStage {
                        raster: r,
                        fields: &fields,
                    },
                )
            };
        assert!(
            stage(
                &db,
                &mut r,
                SampleFieldCollision::Refuse,
                ResultId::new_v4(),
                None
            )
            .is_err()
        );
        let run = ResultId::new_v4();
        let mut p = stage(&db, &mut r, SampleFieldCollision::NumberedPrefix, run, None).unwrap();
        assert_eq!(p.sample_counts.valid, 1);
        assert_eq!(p.sample_counts.missing[&SampleMissing::OutsideCoverage], 1);
        assert_eq!(p.sample_counts.missing[&SampleMissing::Nodata], 1);
        assert_eq!(p.sample_fields[0].name, "dem_2_value");
        assert!(
            db.describe(&result_table(run, "output"))
                .unwrap()
                .is_empty()
        );
        p.commit().unwrap();
        p.retain();
        let sql = format!(
            "SELECT station,ST_Z(geom),DEM_VALUE,dem_2_value,dem_2_valid,dem_2_reason FROM {} ORDER BY station",
            result_table(run, "output")
        );
        let records = db
            .conn()
            .prepare(&sql)
            .unwrap()
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, f64>(1)?,
                    r.get::<_, Option<String>>(2)?,
                    r.get::<_, Option<f64>>(3)?,
                    r.get::<_, bool>(4)?,
                    r.get::<_, Option<String>>(5)?,
                ))
            })
            .unwrap()
            .collect::<std::result::Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(
            records,
            vec![
                ("A".into(), 6099., None, Some(141.), true, None),
                (
                    "B".into(),
                    41.,
                    Some("a".into()),
                    None,
                    false,
                    Some("outside_coverage".into())
                ),
                (
                    "C".into(),
                    4777.,
                    Some("untouched".into()),
                    None,
                    false,
                    Some("nodata".into())
                )
            ]
        );
        let same = stage(
            &db,
            &mut r,
            SampleFieldCollision::NumberedPrefix,
            ResultId::new_v4(),
            Some(&result_table(run, "edges")),
        )
        .unwrap();
        assert_eq!(p.input_hash, same.input_hash);
        assert_eq!(p.output_hash, same.output_hash);
        assert_eq!(same.delta.unchanged, 3);
    }
}
