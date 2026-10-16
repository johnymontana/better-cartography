//! Local constraint proof, distinct from visible/render extents. Keep the
//! existing SQL transform and WKB reader; never accept a clipped remainder.
use crate::db::{clip_expr_with_functions, transform_sql_with_functions};
use crate::sql_functions::SqlFunctions;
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
        let Some(table) = self.constraint_base_table(table, geometry_column)? else {
            return Ok(None);
        };
        let column = quote_ident(geometry_column);
        let clipped =
            clip_expr_with_functions("geom", source_crs, target_crs, SqlFunctions::System)
                .unwrap_or_else(|| "geom".into());
        let transformed =
            transform_sql_with_functions("geom", source_crs, target_crs, SqlFunctions::System);
        let sql=format!("WITH selected AS MATERIALIZED (SELECT {column} AS geom FROM {table} WHERE rowid = ?),
            bounded AS MATERIALIZED (SELECT geom FROM selected WHERE geom IS NOT NULL AND NOT system.main.ST_IsEmpty(geom) AND system.main.ST_NPoints(geom) BETWEEN 1 AND {MAX_POINTS}),
            eligible AS MATERIALIZED (SELECT geom FROM bounded WHERE system.main.ST_IsValid(geom) AND system.main.ST_Equals(geom,{clipped}) AND system.main.octet_length(system.main.ST_AsWKB(geom)) <= {MAX_WKB}),
            transformed AS MATERIALIZED (SELECT geom,{transformed} AS mapped FROM eligible)
            SELECT system.main.ST_AsWKB(geom),system.main.ST_AsWKB(mapped),system.main.ST_XMin(mapped),system.main.ST_YMin(mapped),system.main.ST_XMax(mapped),system.main.ST_YMax(mapped)
            FROM transformed WHERE mapped IS NOT NULL AND NOT system.main.ST_IsEmpty(mapped) AND system.main.ST_IsValid(mapped)
            AND system.main.ST_NPoints(mapped)=system.main.ST_NPoints(geom) AND system.main.octet_length(system.main.ST_AsWKB(mapped)) <= {MAX_WKB}");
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

    #[test]
    fn strict_constraint_proof_rejects_replacement_scans_and_views_before_source_sql() {
        let db = Database::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE proof AS SELECT 0::BIGINT AS rowid, ST_Point(0,0) AS geom")
            .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("replacement.parquet");
        db.execute_batch(&format!(
            "COPY proof TO {} (FORMAT PARQUET); CREATE VIEW external_geometry AS SELECT * FROM read_parquet({})",
            crate::quote_literal(&path.to_string_lossy()), crate::quote_literal(&path.to_string_lossy()),
        )).unwrap();
        let file = std::fs::read(&path).unwrap();
        let modified = std::fs::metadata(&path).unwrap().modified().unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        for table in [
            path.to_string_lossy().into_owned(),
            format!(
                "http://{}/replacement.parquet",
                listener.local_addr().unwrap()
            ),
            "external_geometry".into(),
            "absent".into(),
        ] {
            let (proof, statements) = db
                .statements_run_by(|| {
                    db.strict_feature_extent(&table, "geom", 0, "EPSG:3857", "EPSG:3857")
                })
                .unwrap();
            assert!(proof.unwrap().is_none(), "untrusted source {table}");
            assert!(
                statements
                    .iter()
                    .any(|sql| sql.contains("system.main.duckdb_tables()")),
                "metadata gate must actually run: {statements:?}"
            );
            assert!(
                statements
                    .iter()
                    .all(|sql| !sql.starts_with("WITH selected AS MATERIALIZED")),
                "no source-named SQL may bind: {statements:?}"
            );
        }
        assert_eq!(std::fs::read(&path).unwrap(), file);
        assert_eq!(
            std::fs::metadata(path).unwrap().modified().unwrap(),
            modified
        );
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
        assert_eq!(
            db.strict_feature_extent("proof", "geom", 0, "EPSG:3857", "EPSG:3857")
                .unwrap(),
            Some(Bbox::new(0., 0., 0., 0.))
        );
    }

    #[test]
    fn strict_constraint_proof_uses_immutable_metadata_and_shared_qualified_geometry_sql() {
        let db = Database::open_in_memory().unwrap();
        // An unrelated external-reader view must never be rebound by metadata
        // enumeration, including after its source disappears.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("gone.parquet");
        db.execute_batch(&format!(
            "CREATE TABLE proof AS SELECT 0::BIGINT AS rowid, ST_Point(0,0) AS geom; \
             COPY proof TO {} (FORMAT PARQUET); \
             CREATE VIEW unrelated_external AS SELECT * FROM read_parquet({}); \
             INSERT INTO proof VALUES (1,ST_GeomFromText('MULTIPOINT ((0 80),(0 89))'))",
            crate::quote_literal(&path.to_string_lossy()),
            crate::quote_literal(&path.to_string_lossy()),
        ))
        .unwrap();
        std::fs::remove_file(path).unwrap();
        db.execute_batch(
            "CREATE SCHEMA hostile; SET search_path='hostile,main';
            CREATE MACRO hostile.duckdb_tables() AS TABLE SELECT error('shadowed tables');
            CREATE MACRO hostile.duckdb_databases() AS TABLE SELECT error('shadowed catalogs');
            CREATE MACRO hostile.pragma_table_info(t) AS TABLE SELECT error('shadowed columns');
            CREATE MACRO hostile.current_database() AS 'other';
            CREATE MACRO hostile.lower(t) AS error('shadowed lower');
            CREATE MACRO hostile.octet_length(t) AS error('shadowed length');
            CREATE MACRO hostile.ST_IsEmpty(g) AS error('shadowed empty');
            CREATE MACRO hostile.ST_IsValid(g) AS error('shadowed valid');
            CREATE MACRO hostile.ST_NPoints(g) AS error('shadowed points');
            CREATE MACRO hostile.ST_Equals(a,b) AS error('shadowed equals');
            CREATE MACRO hostile.ST_AsWKB(g) AS error('shadowed WKB');
            CREATE MACRO hostile.ST_Transform(g,s,t,a) AS error('shadowed transform');
            CREATE MACRO hostile.ST_GeomFromText(t) AS error('shadowed WKT');
            CREATE MACRO hostile.ST_Difference(a,b) AS error('shadowed difference');
            CREATE MACRO hostile.ST_MakeValid(g) AS error('shadowed repair');
            CREATE MACRO hostile.ST_CollectionExtract(g) AS error('shadowed extract');
            CREATE MACRO hostile.ST_XMin(g) AS error('shadowed xmin');
            CREATE MACRO hostile.ST_XMax(g) AS error('shadowed xmax');
            CREATE MACRO hostile.ST_YMin(g) AS error('shadowed ymin');
            CREATE MACRO hostile.ST_YMax(g) AS error('shadowed ymax');",
        )
        .unwrap();
        assert_eq!(
            db.strict_feature_extent("proof", "geom", 0, "EPSG:4326", "EPSG:3857")
                .unwrap(),
            Some(Bbox::new(0., 0., 0., 0.))
        );
        assert!(
            db.strict_feature_extent("proof", "geom", 1, "EPSG:4326", "EPSG:3857")
                .unwrap()
                .is_none(),
            "shadowing cannot certify a clipped remainder"
        );
        assert!(
            db.execute_batch("CREATE MACRO system.main.duckdb_tables() AS TABLE SELECT 1")
                .is_err()
        );
        assert!(
            db.execute_batch("CREATE MACRO system.main.ST_IsValid(g) AS true")
                .is_err()
        );
        // Function selection occurs at construction time, never by replacing
        // text that might also be a quoted column identifier.
        let column = "ST_Transform(odd\"column)";
        db.execute_batch(&format!(
            "ALTER TABLE proof RENAME geom TO {}",
            quote_ident(column)
        ))
        .unwrap();
        assert!(
            db.strict_feature_extent("proof", column, 0, "EPSG:4326", "EPSG:3857")
                .unwrap()
                .is_some()
        );
    }

    #[test]
    fn strict_constraint_proof_refuses_generated_geometry_or_explicit_rowid_expressions() {
        let db = Database::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE generated_geometry(x INTEGER, geom GEOMETRY GENERATED ALWAYS AS (ST_Point(x,0)));
            INSERT INTO generated_geometry(x) VALUES (0);
            CREATE TABLE generated_rowid(x INTEGER, rowid BIGINT GENERATED ALWAYS AS (x), geom GEOMETRY);
            INSERT INTO generated_rowid(x,geom) VALUES(0,ST_Point(0,0));
            CREATE TABLE default_geometry(geom GEOMETRY DEFAULT ST_Point(0,0));
            INSERT INTO default_geometry DEFAULT VALUES").unwrap();
        for table in ["generated_geometry", "generated_rowid", "default_geometry"] {
            let (proof, statements) = db
                .statements_run_by(|| {
                    db.strict_feature_extent(table, "geom", 0, "EPSG:3857", "EPSG:3857")
                })
                .unwrap();
            assert!(proof.unwrap().is_none(), "{table}");
            assert!(
                statements
                    .iter()
                    .all(|sql| !sql.starts_with("WITH selected AS MATERIALIZED")),
                "no expression-bearing source may bind: {statements:?}"
            );
        }
    }

    #[test]
    fn strict_constraint_proof_keeps_original_catalog_identity_through_clone_and_read_capture() {
        let db = Database::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE proof AS SELECT ST_Point(0,0) AS geom")
            .unwrap();
        let original: String = db
            .conn()
            .query_row("SELECT system.main.current_database()", [], |row| {
                row.get(0)
            })
            .unwrap();
        db.execute_batch("ATTACH ':memory:' AS other; CREATE TABLE other.main.foreign_proof AS SELECT ST_Point(0,0) AS geom; USE other").unwrap();
        let clone = db.try_clone().unwrap();
        let capture = db.capture_read_snapshot().unwrap();
        assert!(
            db.strict_feature_extent("foreign_proof", "geom", 0, "EPSG:3857", "EPSG:3857")
                .unwrap()
                .is_none()
        );
        assert!(
            clone
                .strict_feature_extent("proof", "geom", 0, "EPSG:3857", "EPSG:3857")
                .unwrap()
                .is_none(),
            "extra catalogs fail closed"
        );
        db.execute_batch(&format!("USE {}; DETACH other", quote_ident(&original)))
            .unwrap();
        let snapshot = capture.prepare().unwrap();
        for db in [&db, &clone, snapshot.database()] {
            assert_eq!(
                db.strict_feature_extent("proof", "geom", 0, "EPSG:3857", "EPSG:3857")
                    .unwrap(),
                Some(Bbox::new(0., 0., 0., 0.))
            );
        }
        snapshot.validate().unwrap();
        drop(snapshot);
        // Reusing a detached project's alias is not the same project catalog.
        db.execute_batch(&format!("ATTACH ':memory:' AS holder; USE holder; DETACH {}; ATTACH ':memory:' AS {}; CREATE TABLE {}.main.proof AS SELECT ST_Point(0,0) AS geom; USE {}; DETACH holder", quote_ident(&original), quote_ident(&original), quote_ident(&original), quote_ident(&original))).unwrap();
        for db in [&db, &clone] {
            assert!(
                db.strict_feature_extent("proof", "geom", 0, "EPSG:3857", "EPSG:3857")
                    .unwrap()
                    .is_none(),
                "a reused name must not rebind the host identity"
            );
        }
    }
}
