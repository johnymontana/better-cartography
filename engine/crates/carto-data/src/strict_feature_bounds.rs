//! Local constraint proof, distinct from visible/render extents. Keep the
//! existing SQL transform and WKB reader; never accept a clipped remainder.
use crate::db::{clip_expr, transform_sql};
use crate::{DataError, Database, quote_ident};
use carto_core::Bbox;
use geozero::{
    GeomProcessor, GeozeroGeometry,
    error::{GeozeroError, Result},
    wkb::Wkb,
};

const MAX_POINTS: usize = 65_536;
const MAX_WKB: usize = 4 << 20;

#[derive(Default)]
struct FiniteCoordinates {
    points: usize,
    depth: usize,
}
impl GeomProcessor for FiniteCoordinates {
    fn xy(&mut self, x: f64, y: f64, _: usize) -> Result<()> {
        self.points += 1;
        if self.points > MAX_POINTS || !x.is_finite() || !y.is_finite() {
            return Err(GeozeroError::Geometry(
                "unverifiable constraint coordinates".into(),
            ));
        }
        Ok(())
    }
    fn geometrycollection_begin(&mut self, _: usize, _: usize) -> Result<()> {
        self.depth += 1;
        if self.depth > 32 {
            return Err(GeozeroError::Geometry("constraint geometry nesting".into()));
        }
        Ok(())
    }
    fn geometrycollection_end(&mut self, _: usize) -> Result<()> {
        self.depth -= 1;
        Ok(())
    }
}
fn finite(bytes: &[u8]) -> Option<usize> {
    if bytes.len() > MAX_WKB {
        return None;
    }
    let mut check = FiniteCoordinates::default();
    Wkb(bytes).process_geom(&mut check).ok()?;
    (check.points > 0 && check.depth == 0).then_some(check.points)
}

impl Database {
    /// Prove the complete exact feature's finite, unclipped transformed bounds.
    /// None means unprovable, including missing/empty/invalid/oversized geometry
    /// or any difference from projection-domain clipping. No file/tile reader is
    /// involved. Application proof payloads are at most two 4 MiB WKB values.
    pub fn strict_feature_extent(
        &self,
        table: &str,
        geometry_column: &str,
        feature_id: i64,
        source_crs: &str,
        target_crs: &str,
    ) -> std::result::Result<Option<Bbox>, DataError> {
        let (table, column) = (quote_ident(table), quote_ident(geometry_column));
        let clipped = clip_expr("geom", source_crs, target_crs).unwrap_or_else(|| "geom".into());
        let transformed = transform_sql("geom", source_crs, target_crs);
        let sql=format!("WITH selected AS MATERIALIZED (SELECT {column} AS geom FROM {table} WHERE rowid = ?),
            bounded AS MATERIALIZED (SELECT geom FROM selected WHERE geom IS NOT NULL AND NOT ST_IsEmpty(geom) AND ST_NPoints(geom) BETWEEN 1 AND {MAX_POINTS}),
            eligible AS MATERIALIZED (SELECT geom FROM bounded WHERE ST_IsValid(geom) AND ST_Equals(geom,{clipped}) AND octet_length(ST_AsWKB(geom)) <= {MAX_WKB}),
            transformed AS MATERIALIZED (SELECT geom,{transformed} AS mapped FROM eligible)
            SELECT ST_AsWKB(geom),ST_AsWKB(mapped),ST_XMin(mapped),ST_YMin(mapped),ST_XMax(mapped),ST_YMax(mapped)
            FROM transformed WHERE mapped IS NOT NULL AND NOT ST_IsEmpty(mapped) AND ST_IsValid(mapped)
            AND ST_NPoints(mapped)=ST_NPoints(geom) AND octet_length(ST_AsWKB(mapped)) <= {MAX_WKB}");
        let proof = self.run(|conn| {
            let mut statement = conn.prepare(&sql)?;
            let mut rows = statement.query([feature_id])?;
            let Some(row) = rows.next()? else {
                return Ok(None);
            };
            let source: Vec<u8> = row.get(0)?;
            let mapped: Vec<u8> = row.get(1)?;
            let bounds = [row.get::<_, f64>(2)?, row.get(3)?, row.get(4)?, row.get(5)?];
            if rows.next()?.is_some() {
                return Ok(None);
            }
            Ok(Some((source, mapped, bounds)))
        })?;
        let Some((source, mapped, bounds)) = proof else {
            return Ok(None);
        };
        let (Some(a), Some(b)) = (finite(&source), finite(&mapped)) else {
            return Ok(None);
        };
        if a != b
            || !bounds.iter().all(|v| v.is_finite())
            || bounds[0] > bounds[2]
            || bounds[1] > bounds[3]
        {
            return Ok(None);
        }
        Ok(Some(Bbox::new(bounds[0], bounds[1], bounds[2], bounds[3])))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strict_constraint_bounds_require_complete_finite_valid_bounded_local_geometry() {
        let db = Database::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE proof(rowid BIGINT, geom GEOMETRY);\n            INSERT INTO proof VALUES (0,ST_GeomFromText('LINESTRING (0 0,1 1)')),\n            (1,NULL),(2,ST_GeomFromText('POINT EMPTY')),\n            (3,ST_GeomFromText('POLYGON ((0 0,1 1,0 1,1 0,0 0))'));\n            INSERT INTO proof SELECT 4,ST_MakeLine(list(ST_Point(i,0) ORDER BY i)) FROM range(65537) points(i);").unwrap();
        assert_eq!(
            db.strict_feature_extent("proof", "geom", 0, "EPSG:3857", "EPSG:3857")
                .unwrap(),
            Some(Bbox::new(0., 0., 1., 1.))
        );
        for id in [1, 2, 3, 4, 999] {
            assert!(
                db.strict_feature_extent("proof", "geom", id, "EPSG:3857", "EPSG:3857")
                    .ok()
                    .flatten()
                    .is_none(),
                "unprovable feature {id}"
            );
        }
        // A finite aggregate extent alone cannot certify every part. The actual
        // existing WKB reader must also reject NaN and infinity coordinates.
        for x in [f64::NAN, f64::INFINITY] {
            let mut bytes = vec![1, 1, 0, 0, 0];
            bytes.extend(x.to_le_bytes());
            bytes.extend(0f64.to_le_bytes());
            assert!(finite(&bytes).is_none());
        }
    }
}
