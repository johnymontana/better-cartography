//! Topology is checked in the layer's raw coordinate plane. Individual
//! validity, edge agreement and connectivity answer separate questions.
//! No query here infers a geodesic distance or repairs a polygon coverage.
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::*;

pub const MAX_ROWS: u64 = 4096;
const MAX_VERTICES: u64 = 100_000;
const MAX_PER_GEOMETRY: u64 = 16_384;
const MAX_COVERAGE_ROWS: u64 = 128;
const MAX_COVERAGE_VERTICES: u64 = 8192;
const MAX_DETAILS: usize = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum GeometryProblem {
    Missing,
    Empty,
    InvalidHoles,
    SelfIntersection,
    InvalidGeometry,
    Collapsed,
    DuplicateVertices,
    DuplicateGeometry,
    Overlap,
    NarrowGap,
    UnmatchedEdge,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GeometryDiagnostic {
    /// Stable source key. A coverage diagnostic also names the adjacent key.
    pub key: String,
    pub neighbor: Option<String>,
    /// For a native selection only while the inspection revision is current.
    pub row_id: i64,
    pub reason: GeometryProblem,
    /// Source-coordinate extent of the affected feature or invalid edges.
    pub bounds: Option<[f64; 4]>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GeometryFindings {
    pub rows: u64,
    pub invalid: u64,
    pub empty_or_missing: u64,
    pub coverage_checked: bool,
    pub problem_count: u64,
    /// First 256 in stable key order, individual findings before edge pairs.
    pub diagnostics: Vec<GeometryDiagnostic>,
    pub warnings: Vec<String>,
}

impl GeometryFindings {
    fn add(&mut self, diagnostic: GeometryDiagnostic) {
        self.problem_count += 1;
        if self.diagnostics.len() < MAX_DETAILS {
            self.diagnostics.push(diagnostic);
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GeometryShape {
    pub geometry_type: String,
    pub pieces: u64,
    /// Planar area in squared CRS coordinate units.
    pub area: f64,
    /// Line length plus polygon-ring perimeter in CRS coordinate units.
    pub length: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RepairChange {
    pub key: String,
    /// Null geometry is carried through unchanged and has no shape.
    pub before: Option<GeometryShape>,
    pub after: Option<GeometryShape>,
    pub collapsed_pieces: u64,
    pub empty_or_missing: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RepairReview {
    pub algorithm: String,
    pub changed: u64,
    pub collapsed: u64,
    pub empty_or_missing: u64,
    pub changes: Vec<RepairChange>,
}

fn bounds(row: &duckdb::Row<'_>, offset: usize) -> Result<Option<[f64; 4]>, DataError> {
    let mut result = [0.; 4];
    for (i, value) in result.iter_mut().enumerate() {
        let Some(coord) = row.get::<_, Option<f64>>(offset + i)? else {
            return Ok(None);
        };
        if !coord.is_finite() {
            return Ok(None);
        }
        *value = coord;
    }
    Ok(Some(result))
}

fn check_budget(
    db: &Database,
    source: &str,
    geom: &str,
    filter: &str,
) -> Result<(u64, u64), DataError> {
    let (rows, vertices, largest): (u64,u64,u64) = db.conn().query_row(&format!(
        "SELECT system.main.count(*), coalesce(system.main.sum(system.main.ST_NPoints({geom})), 0)::UBIGINT,
         coalesce(system.main.max(system.main.ST_NPoints({geom})), 0)
         FROM {source} {filter}"),[], |r| Ok((r.get(0)?, r.get(1)?,r.get(2)?)))?;
    if rows > MAX_ROWS || vertices > MAX_VERTICES || largest > MAX_PER_GEOMETRY {
        return Err(invalid(
            "Geometry checks and repair support 4,096 features and 100,000 vertices, at most 16,384 per feature. Extract a smaller set first.",
        ));
    }
    Ok((rows, vertices))
}

impl ExtractInput {
    /// Inspect and fingerprint the same stable snapshot on a dedicated
    /// connection. A refused or interrupted worker never publishes data.
    pub fn check_geometry(
        &self,
        db: Database,
        tolerance: Option<f64>,
        control: &TerrainReadControl,
    ) -> Result<(ExtractSnapshot, GeometryFindings), DataError> {
        if tolerance.is_some_and(|t| !t.is_finite() || t < 0.) {
            return Err(invalid(
                "Coverage tolerance must be finite and non-negative",
            ));
        }
        let _guard = InterruptGuard::new(
            db.conn(),
            Arc::clone(control.cancellation_token()),
            "geometry-check",
        )
        .map_err(|e| invalid(e.to_string()))?;
        db.conn().execute_batch("BEGIN")?;
        let source = self.estimate(&db)?.qualified;
        let geom = quote_ident(&self.geometry);
        let key = self.key_expr();
        let (count, vertices) = check_budget(&db, &source, &geom, "")?;
        let snapshot = self.snapshot(&db, control)?;
        let mut report = GeometryFindings {
            rows: count,
            invalid: 0,
            empty_or_missing: 0,
            coverage_checked: false,
            problem_count: 0,
            diagnostics: vec![],
            warnings: vec![
                "Checks use planar source coordinates. Network connectivity is not tested.".into(),
            ],
        };
        let mut polygonal = count > 0;
        let features = format!("SELECT {key} AS k, rowid AS rid, {geom} AS g FROM {source}");
        let query = format!(
            "WITH items AS MATERIALIZED ({features})
            SELECT k, rid, system.main.ST_GeometryType(g)::VARCHAR, system.main.ST_IsEmpty(g),
                system.main.ST_IsValid(g), system.main.ST_IsSimple(system.main.ST_ExteriorRing(g)),
                system.main.ST_NInteriorRings(g),
                system.main.ST_NPoints(g) > system.main.ST_NPoints(system.main.ST_RemoveRepeatedPoints(g)),
                system.main.count(*) OVER (PARTITION BY system.main.sha256(system.main.ST_AsWKB(g))),
                system.main.ST_XMin(g),system.main.ST_YMin(g),system.main.ST_XMax(g),system.main.ST_YMax(g),
                CASE WHEN NOT system.main.ST_IsValid(g) THEN
                    system.main.ST_Dimension(system.main.ST_MakeValid(g,'LINEWORK')) < system.main.ST_Dimension(g) END
             FROM items ORDER BY k"
        );
        let mut stmt = db.conn().prepare(&query)?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            control
                .check_cancelled()
                .map_err(|_| invalid("cancelled"))?;
            let family = row.get::<_, Option<String>>(2)?;
            let mut reasons = Vec::new();
            polygonal &= matches!(family.as_deref(), Some("POLYGON" | "MULTIPOLYGON"));
            if family.is_none() || row.get::<_, bool>(3)? {
                report.empty_or_missing += 1;
                reasons.push(if family.is_none() {
                    GeometryProblem::Missing
                } else {
                    GeometryProblem::Empty
                });
            } else {
                if !row.get::<_, bool>(4)? {
                    report.invalid += 1;
                    reasons.push(if row.get::<_, bool>(13)? {
                        GeometryProblem::Collapsed
                    } else if row.get::<_, Option<bool>>(5)? == Some(false) {
                        GeometryProblem::SelfIntersection
                    } else if row.get::<_, Option<u64>>(6)?.unwrap_or(0) > 0 {
                        GeometryProblem::InvalidHoles
                    } else {
                        GeometryProblem::InvalidGeometry
                    });
                }
                if row.get::<_, bool>(7)? {
                    reasons.push(GeometryProblem::DuplicateVertices);
                }
                if row.get::<_, u64>(8)? > 1 {
                    reasons.push(GeometryProblem::DuplicateGeometry);
                }
            }
            for reason in reasons {
                report.add(GeometryDiagnostic {
                    key: row.get(0)?,
                    neighbor: None,
                    row_id: row.get(1)?,
                    reason,
                    bounds: bounds(row, 9)?,
                });
            }
        }
        if let Some(tolerance) = tolerance {
            if !polygonal || report.invalid != 0 || report.empty_or_missing != 0 {
                report.warnings.push(
                    "Coverage skipped. Use individually valid, nonempty polygons or multipolygons."
                        .into(),
                );
            } else if count > MAX_COVERAGE_ROWS || vertices > MAX_COVERAGE_VERTICES {
                report.warnings.push(
                    "Coverage skipped. Select at most 128 polygons with 8,192 vertices in total."
                        .into(),
                );
            } else {
                coverage(&db, &features, tolerance, &mut report, control)?;
            }
        }
        if report.problem_count > report.diagnostics.len() as u64 {
            report.warnings.push(
                "Showing the first 256 diagnostics. Extract a smaller selection to inspect more."
                    .into(),
            );
        }
        Ok((snapshot, report))
    }
}

// Pairwise checks retain both stable source identifiers. Test actual invalid
// edges rather than treating arbitrary nearby polygons as coverage gaps.
fn coverage(
    db: &Database,
    features: &str,
    tolerance: f64,
    report: &mut GeometryFindings,
    control: &TerrainReadControl,
) -> Result<(), DataError> {
    let query = format!(
        "WITH items AS MATERIALIZED ({features}), pairs AS MATERIALIZED (
        SELECT a.k AS k, b.k AS neighbor, a.rid AS rid, a.g AS ga, b.g AS gb,
            system.main.ST_CoverageInvalidEdges([a.g,b.g], ?) AS edges
        FROM items a JOIN items b ON a.k < b.k)
        SELECT k,neighbor,rid,system.main.ST_Area(system.main.ST_Intersection(ga,gb)) > 0,
            system.main.ST_Disjoint(ga,gb),
            system.main.ST_XMin(edges),system.main.ST_YMin(edges),system.main.ST_XMax(edges),system.main.ST_YMax(edges)
        FROM pairs WHERE edges IS NOT NULL ORDER BY k,neighbor"
    );
    let mut stmt = db.conn().prepare(&query)?;
    let mut rows = stmt.query([tolerance])?;
    while let Some(row) = rows.next()? {
        control
            .check_cancelled()
            .map_err(|_| invalid("cancelled"))?;
        let reason = if row.get::<_, bool>(3)? {
            GeometryProblem::Overlap
        } else if row.get::<_, bool>(4)? {
            GeometryProblem::NarrowGap
        } else {
            GeometryProblem::UnmatchedEdge
        };
        report.add(GeometryDiagnostic {
            key: row.get(0)?,
            neighbor: Some(row.get(1)?),
            row_id: row.get(2)?,
            reason,
            bounds: bounds(row, 5)?,
        });
    }
    report.coverage_checked = true;
    report.warnings.push("Shared-edge checks are pairwise. Only gaps within the requested tolerance are candidates. No outer boundary is assumed.".into());
    Ok(())
}

pub(super) fn repair_projection(
    db: &Database,
    source: &str,
    geom: &str,
    filter: &str,
) -> Result<String, DataError> {
    check_budget(db, source, geom, filter)?;
    let unsupported: u64 = db.conn().query_row(&format!(
        "SELECT system.main.count(*) FROM (SELECT {geom} AS g FROM {source} {filter})
         WHERE NOT system.main.ST_IsValid(g)
           AND (system.main.ST_HasZ(g) OR system.main.ST_HasM(g)
           OR system.main.ST_GeometryType(g)::VARCHAR NOT IN ('POLYGON','MULTIPOLYGON','LINESTRING','MULTILINESTRING'))"
    ),[], |r| r.get(0))?;
    if unsupported != 0 {
        return Err(invalid(
            "Repair only supports invalid 2D line and polygon features. Select compatible keys.",
        ));
    }
    Ok(format!(
        "* REPLACE (CASE WHEN NOT system.main.ST_IsValid({geom}) THEN system.main.ST_MakeValid({geom},'LINEWORK') ELSE {geom} END AS {geom})"
    ))
}

fn shape(row: &duckdb::Row<'_>, offset: usize) -> Result<Option<GeometryShape>, DataError> {
    let Some(geometry_type) = row.get::<_, Option<String>>(offset)? else {
        return Ok(None);
    };
    let shape = GeometryShape {
        geometry_type,
        pieces: row.get(offset + 1)?,
        area: row.get(offset + 2)?,
        length: row.get(offset + 3)?,
    };
    if !shape.area.is_finite() || !shape.length.is_finite() {
        return Err(invalid("A geometry has non-finite planar dimensions"));
    }
    Ok(Some(shape))
}

pub(super) fn repair_review(
    db: &Database,
    source: &str,
    target: &str,
    key: &str,
    geom: &str,
) -> Result<RepairReview, DataError> {
    let metrics = |g: &str| {
        format!(
        "system.main.ST_GeometryType({g})::VARCHAR,
         CASE WHEN system.main.ST_IsEmpty({g}) THEN 0 ELSE system.main.len(system.main.ST_Dump({g})) END,
         system.main.ST_Area({g}),system.main.ST_Length({g})+system.main.ST_Perimeter({g})"
    )
    };
    let query = format!(
        "WITH compared AS (
            SELECT a.{key} AS k,a.{geom} AS g,b.{geom} AS h
            FROM {source} a JOIN {target} b ON a.{key}=b.{key}
        )
        SELECT CAST(k AS VARCHAR), {}, {},
            system.main.len(system.main.list_filter(system.main.ST_Dump(h),
                lambda p: system.main.ST_Dimension(p.geom)<system.main.ST_Dimension(g))),
            g IS NULL OR system.main.ST_IsEmpty(g),
            system.main.ST_IsValid(h), h IS NULL OR system.main.ST_IsEmpty(h)
        FROM compared WHERE g IS NULL OR system.main.ST_IsEmpty(g) OR NOT system.main.ST_IsValid(g)
        ORDER BY CAST(k AS VARCHAR)",
        metrics("g"),
        metrics("h")
    );
    let mut stmt = db.conn().prepare(&query)?;
    let mut rows = stmt.query([])?;
    let mut review = RepairReview {
        algorithm: "DuckDB spatial 1.5.6 / GEOS MakeValid Linework v1".into(),
        changed: 0,
        collapsed: 0,
        empty_or_missing: 0,
        changes: vec![],
    };
    while let Some(row) = rows.next()? {
        if review.changes.len() == MAX_DETAILS {
            return Err(invalid(
                "Select at most 256 invalid, empty or missing geometries per repair for full review",
            ));
        }
        let empty_or_missing: bool = row.get(10)?;
        let collapsed_pieces = row.get::<_, Option<u64>>(9)?.unwrap_or(0);
        if empty_or_missing {
            review.empty_or_missing += 1;
        } else {
            if row.get::<_, bool>(12)? || !row.get::<_, bool>(11)? {
                return Err(invalid(
                    "Repair did not yield a nonempty valid result for every affected feature",
                ));
            }
            review.changed += 1;
            review.collapsed += u64::from(collapsed_pieces > 0);
        }
        review.changes.push(RepairChange {
            key: row.get(0)?,
            before: shape(row, 1)?,
            after: shape(row, 5)?,
            collapsed_pieces,
            empty_or_missing,
        });
    }
    Ok(review)
}
