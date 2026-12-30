//! GEOS coverage simplification through the pinned DuckDB spatial extension.
//! Sort by logical key for a reproducible pairing. Only unprotected polygons
//! enter the simplifier, with boundary movement disabled. Every perimeter,
//! including that of a protected neighbor, is therefore fixed.
use super::{
    ExtractInput, InterruptGuard, PreparedDerivedVector, invalid, quote_ident, quote_literal,
};
use crate::{DataError, Database, db::GEN_GEOM};
use carto_core::{
    coverage::*,
    derived::GENERATION_PREFIX,
    editable::{Geometry, Surface},
};
use carto_terrain::TerrainReadControl;
use gdal::vector::Geometry as Ogr;
use std::sync::Arc;

type Result<T> = std::result::Result<T, DataError>;

#[derive(Clone)]
pub struct CoverageGeneration {
    pub variant: CoverageVariant,
    pub before: Surface,
    pub after: Surface,
}

fn topology(geometry: &Geometry) -> Result<Vec<usize>> {
    let mut rings = match geometry {
        Geometry::Polygon(p) => vec![p.len()],
        Geometry::MultiPolygon(areas) => areas.iter().map(Vec::len).collect(),
        _ => {
            return Err(invalid(
                "Scale variants require polygon or multipolygon coverage.",
            ));
        }
    };
    rings.sort_unstable();
    Ok(rings)
}

// The style join exposes both table namespaces. Keep source expressions
// unambiguous, including ordinary fields like source_key.
fn reserved(columns: &[carto_core::derived::DerivedColumn]) -> bool {
    columns.iter().any(|c| {
        [GEN_GEOM, "__carto_coverage_key", "__carto_coverage_basis"]
            .iter()
            .any(|name| c.name.eq_ignore_ascii_case(name))
    })
}

fn output_digest(table: &str) -> String {
    format!("(SELECT system.main.sha256(system.main.string_agg(
        system.main.sha256(__carto_coverage_key) || system.main.sha256(system.main.ST_AsWKB({GEN_GEOM})),'' ORDER BY __carto_coverage_key))
        FROM {table})")
}

impl Database {
    /// A variant can join #11's render path only while *every* physical row
    /// still represents its original key and geometry. Reordering, partial
    /// matches or tampering fall back to the whole original layer.
    pub fn coverage_current(
        &self,
        table: &str,
        geometry: &str,
        crs: &str,
        v: &CoverageVariant,
    ) -> Result<bool> {
        if crs != v.crs {
            return Ok(false);
        }
        let Some(target) = self.constraint_base_table(&v.table, GEN_GEOM)? else {
            return Ok(false);
        };
        let input = ExtractInput {
            table: table.into(),
            geometry: geometry.into(),
            key: v.settings.key_column.clone(),
        };
        let plan = input.estimate(self)?;
        if plan.rows != v.counts.rows as u64 || reserved(&plan.columns) {
            return Ok(false);
        }
        let source = plan.qualified;
        let geom = quote_ident(geometry);
        let key = quote_ident(&input.key);
        let digest = output_digest(&target);
        let sql = format!(
            "SELECT system.main.count(*)=? AND system.main.count(DISTINCT r.rowid)=?
            AND system.main.bool_and(r.__carto_coverage_key=CAST(s.{key} AS VARCHAR)
            AND r.__carto_coverage_basis=system.main.sha256(system.main.ST_AsWKB(s.{geom}))
            AND s.{geom} IS NOT NULL AND s.{key} IS NOT NULL)
            AND {digest}=? FROM {source} s JOIN {target} r ON s.rowid=r.rowid"
        );
        Ok(self.conn().query_row(
            &sql,
            duckdb::params![plan.rows, plan.rows, v.output_snapshot],
            |r| r.get(0),
        )?)
    }
}

impl ExtractInput {
    pub fn prepare_coverage(
        &self,
        db: Database,
        table: String,
        crs: String,
        settings: CoverageSettings,
        control: &TerrainReadControl,
    ) -> Result<PreparedDerivedVector<CoverageGeneration>> {
        settings.validate().map_err(invalid)?;
        if self.key != settings.key_column
            || !table
                .strip_prefix(GENERATION_PREFIX)
                .is_some_and(|s| s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        {
            return Err(invalid(
                "Invalid key or destination for a coverage variant.",
            ));
        }
        let factor=super::editable::units(&crs).1.ok_or_else(||invalid("Use a projected EPSG CRS with known linear units. Geographic and antimeridian data require a suitable projection first."))?;
        let tolerance = settings.ground_metres() / factor;
        let gap = settings.gap_metres / factor;
        if !tolerance.is_finite() || tolerance <= 0. || !gap.is_finite() {
            return Err(invalid("Unrepresentable tolerance."));
        }
        let guard = InterruptGuard::new(
            db.conn(),
            Arc::clone(control.cancellation_token()),
            "coverage",
        )
        .map_err(|e| invalid(e.to_string()))?;
        db.conn().execute_batch("BEGIN")?;
        let input = self.local_snapshot(&db, false, control)?;
        if input.features.is_empty()
            || settings
                .protected_keys
                .iter()
                .any(|k| !input.snapshot.features.contains_key(k))
        {
            return Err(invalid(
                "Choose a nonempty polygon layer and existing protected keys.",
            ));
        }
        for f in &input.features {
            topology(&f.geometry)?;
        }
        if reserved(&input.snapshot.columns) {
            return Err(invalid(
                "Rename fields that conflict with reserved coverage rendering columns.",
            ));
        }
        let before = Surface::for_features(&input.features).map_err(invalid)?;
        let source = self.estimate(&db)?.qualified;
        let geom = quote_ident(&self.geometry);
        let key = quote_ident(&self.key);
        let all = format!("system.main.list({geom} ORDER BY {})", self.key_expr());
        let valid =
            format!("SELECT system.main.ST_CoverageInvalidEdges({all},?) IS NULL FROM {source}");
        if !db
            .conn()
            .query_row(&valid, [gap], |r| r.get::<_, bool>(0))?
        {
            return Err(invalid(
                "Invalid input coverage. Check overlaps, unmatched edges and narrow gaps before simplifying.",
            ));
        }
        let mut output = input.features;
        let moving: Vec<_> = output
            .iter_mut()
            .filter(|f| !settings.protected_keys.contains(&f.id))
            .collect();
        let staging = quote_ident(&format!("{table}_candidates"));
        db.conn().execute_batch(&format!(
            "CREATE TEMP TABLE {staging} (k VARCHAR PRIMARY KEY, value_wkb BLOB)"
        ))?;
        if !moving.is_empty() {
            let excluded = settings
                .protected_keys
                .iter()
                .map(|k| quote_literal(k))
                .collect::<Vec<_>>();
            let filter = if excluded.is_empty() {
                String::new()
            } else {
                format!("WHERE {} NOT IN ({})", self.key_expr(), excluded.join(","))
            };
            let simplify = format!(
                "SELECT system.main.ST_AsWKB(system.main.ST_CoverageSimplify({all},?,false)) FROM {source} {filter}"
            );
            let bytes = db
                .conn()
                .query_row(&simplify, [tolerance], |r| r.get::<_, Vec<u8>>(0))?;
            let collection = Ogr::from_wkb(&bytes).map_err(|e| invalid(e.to_string()))?;
            if collection.geometry_name() != "GEOMETRYCOLLECTION"
                || collection.geometry_count() != moving.len()
            {
                return Err(invalid(
                    "Simplification changed the number of features. Nothing was replaced.",
                ));
            }
            let mut insert = db
                .conn()
                .prepare(&format!("INSERT INTO {staging} VALUES (?,?)"))?;
            for (i, f) in moving.into_iter().enumerate() {
                control
                    .check_cancelled()
                    .map_err(|_| invalid("cancelled"))?;
                let bytes = collection
                    .get_geometry(i)
                    .wkb()
                    .map_err(|e| invalid(e.to_string()))?;
                let geometry = super::editable::decode(&bytes)?;
                if topology(&geometry)? != topology(&f.geometry)? {
                    return Err(invalid(
                        "Simplification would lose an island, part or hole.",
                    ));
                }
                insert.execute(duckdb::params![f.id, bytes])?;
                f.geometry = geometry;
            }
        }
        let target = quote_ident(&table);
        let index = quote_ident(&format!("{table}_rtree"));
        db.conn().execute_batch(&format!("CREATE TABLE {target} AS
            SELECT s.rowid AS rowid, CAST(s.{key} AS VARCHAR) AS __carto_coverage_key,
                system.main.sha256(system.main.ST_AsWKB(s.{geom})) AS __carto_coverage_basis,
                CASE WHEN c.k IS NULL THEN s.{geom} ELSE system.main.ST_GeomFromWKB(c.value_wkb) END AS {GEN_GEOM}
            FROM {source} s LEFT JOIN {staging} c ON CAST(s.{key} AS VARCHAR)=c.k;
            DROP TABLE {staging}; CREATE INDEX {index} ON {target} USING RTREE({GEN_GEOM});"))?;
        // GEOS uses effective triangle area. Also enforce a symmetric metric
        // displacement bound, unambiguous majority area correspondence, and
        // an identical union so no corridor or void can appear or disappear.
        let check=format!("WITH pairs AS (
            SELECT s.{geom} AS a,r.{GEN_GEOM} AS b,r.__carto_coverage_key AS k
            FROM {source} s JOIN {target} r ON s.rowid=r.rowid)
            SELECT system.main.bool_and(system.main.ST_IsValid(b) AND NOT system.main.ST_IsEmpty(b)
                AND system.main.ST_Area(system.main.ST_Intersection(a,b))*2 > greatest(system.main.ST_Area(a),system.main.ST_Area(b))
                AND system.main.ST_CoveredBy(system.main.ST_Boundary(a),system.main.ST_Buffer(system.main.ST_Boundary(b),?))
                AND system.main.ST_CoveredBy(system.main.ST_Boundary(b),system.main.ST_Buffer(system.main.ST_Boundary(a),?)))
            AND system.main.ST_CoverageInvalidEdges(system.main.list(b ORDER BY k),?) IS NULL
            AND system.main.ST_Equals(system.main.ST_CoverageUnion(system.main.list(a ORDER BY k)),system.main.ST_CoverageUnion(system.main.list(b ORDER BY k))),
            system.main.count(*) FILTER (WHERE NOT system.main.ST_Equals(a,b))::UBIGINT
            FROM pairs");
        let (valid, changed): (bool, u64) =
            db.conn()
                .query_row(&check, [tolerance, tolerance, gap], |r| {
                    Ok((r.get(0)?, r.get(1)?))
                })?;
        if !valid {
            return Err(invalid(
                "The result would change coverage, exceed tolerance or lose a reliable one-to-one match. Use less simplification or protect those features.",
            ));
        }
        let output_snapshot =
            db.conn()
                .query_row(&format!("SELECT {}", output_digest(&target)), [], |r| {
                    r.get(0)
                })?;
        let after = Surface::for_features(&output).map_err(invalid)?;
        let nodes = |s: &Surface| s.paths.iter().map(|path| path.points.len()).sum::<usize>();
        let counts = CoverageCounts {
            rows: output.len(),
            changed: changed as usize,
            source_vertices: nodes(&before),
            result_vertices: nodes(&after),
        };
        let variant = CoverageVariant {
            drawings: Default::default(),
            algorithm: CoverageAlgorithm::Duckdb156GeosInteriorV1,
            settings,
            table: table.clone(),
            crs,
            source_snapshot: input.snapshot.fingerprint,
            output_snapshot,
            counts,
        };
        drop(guard);
        Ok(PreparedDerivedVector {
            db,
            table,
            descriptor: CoverageGeneration {
                variant,
                before,
                after,
            },
            committed: false,
            published: false,
        })
    }
}
