//! Individual OGC validity and optional polygon coverage are distinct checks.
//! GEOS point/edge locations and measurements use source CRS XY coordinates.
mod geos;
use crate::DataError;
use carto_terrain::TerrainReadControl;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

pub fn engine_version() -> String {
    // GEOS owns this process-lifetime NUL-terminated version string.
    unsafe { std::ffi::CStr::from_ptr(geos_sys::GEOSversion()) }
        .to_string_lossy()
        .into_owned()
}
type Result<T> = std::result::Result<T, DataError>;
fn problem(e: impl ToString) -> DataError {
    DataError::Other(e.to_string())
}
pub(crate) const MAX_FEATURE_BYTES: usize = 512 * 1024;
pub(crate) const MAX_BYTES: usize = 16 * 1024 * 1024;
pub(crate) const MAX_FEATURES: usize = 8_192;
const MAX_DIAGNOSTICS: usize = 10_000;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct GeometryFacts {
    pub family: String,
    pub components: u32,
    pub empty: bool,
    /// Raw source-plane quantities, including for invalid inputs. No claim of
    /// geodesic area or conservation is made for a repaired self-crossing ring.
    pub planar_area: f64,
    pub planar_length: f64,
    pub extent: Option<[f64; 4]>,
}
struct FeatureCheck {
    before: Option<GeometryFacts>,
    invalid: Option<(String, Option<[f64; 4]>)>,
    repair: Option<(GeometryFacts, Vec<u8>)>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FindingCode {
    MissingGeometry,
    EmptyGeometry,
    DuplicateWkb,
    SelfIntersection,
    HoleOutsideShell,
    NestedHoles,
    TooFewPoints,
    InvalidGeometry,
    InvalidCoordinate,
    CoverageMismatch,
    CoverageNarrowGap,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct GeometryFinding {
    pub source_key: String,
    pub code: FindingCode,
    pub detail: String,
    /// In source CRS, inclusive; a point has equal min and max.
    pub location: Option<[f64; 4]>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct RepairChange {
    pub source_key: String,
    pub before: GeometryFacts,
    pub after: GeometryFacts,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum CoverageStatus {
    NotRequested,
    NotApplicable { reason: String },
    Checked { gap_width: f64, valid: bool },
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct GeometryReport {
    pub engine: String,
    pub inspected: usize,
    pub findings: Vec<GeometryFinding>,
    pub individual_invalid: usize,
    pub coverage: CoverageStatus,
    pub repairs: Vec<RepairChange>,
}
pub struct CheckedGeometries {
    pub report: GeometryReport,
    /// Only invalid, explicitly repaired rows. Every other original WKB and all
    /// nongeometry attributes are copied from the same immutable snapshot.
    pub replacements: BTreeMap<String, Vec<u8>>,
}
impl GeometryReport {
    fn add(
        &mut self,
        key: &str,
        code: FindingCode,
        detail: impl Into<String>,
        location: Option<[f64; 4]>,
    ) -> Result<()> {
        if self.findings.len() >= MAX_DIAGNOSTICS {
            return Err(problem(
                "Select fewer features. The diagnostic limit is 10,000.",
            ));
        }
        self.findings.push(GeometryFinding {
            source_key: key.into(),
            code,
            detail: detail.into(),
            location,
        });
        Ok(())
    }
}
fn code(reason: &str) -> FindingCode {
    match reason {
        "Invalid Coordinate" => FindingCode::InvalidCoordinate,
        "Self-intersection" | "Ring Self-intersection" => FindingCode::SelfIntersection,
        "Hole lies outside shell" => FindingCode::HoleOutsideShell,
        "Holes are nested" => FindingCode::NestedHoles,
        "Too few points in geometry component" => FindingCode::TooFewPoints,
        _ => FindingCode::InvalidGeometry,
    }
}
/// Inputs must be read in stable key order from a bounded physical snapshot.
/// None is a SQL NULL geometry, distinct from an empty geometry. gap_width is
/// expressed in documented source CRS units; zero tests exactly shared edges.
pub fn check_geometries(
    rows: &[(String, Option<Vec<u8>>)],
    gap_width: Option<f64>,
    repair: bool,
    control: &TerrainReadControl,
) -> Result<CheckedGeometries> {
    if gap_width.is_some_and(|g| !g.is_finite() || g < 0.) {
        return Err(problem("Coverage gap width must be finite and nonnegative"));
    }
    if rows.len() > MAX_FEATURES || !rows.windows(2).all(|p| p[0].0 < p[1].0) {
        return Err(problem(
            "Choose at most 8,192 features with unique, ordered source keys",
        ));
    }
    let mut bytes = 0;
    for (key, wkb) in rows {
        if key.trim().is_empty() || key.len() > 512 || key.chars().any(char::is_control) {
            return Err(problem(
                "Each checked feature needs a stable source identifier",
            ));
        }
        let n = wkb.as_ref().map_or(0, Vec::len);
        if n > MAX_FEATURE_BYTES {
            return Err(problem("One geometry exceeds the 512 KiB inspection limit"));
        }
        bytes += n;
        if bytes > MAX_BYTES {
            return Err(problem(
                "Geometry validation supports at most 16 MiB of source WKB per run",
            ));
        }
    }
    let _budget = control
        .reserve_bytes((bytes as u64) * 8 + (rows.len() as u64) * 2048 + 1024)
        .map_err(problem)?;
    let ctx = geos::Context::new(control)?;
    let mut report = GeometryReport {
        engine: engine_version(),
        inspected: rows.len(),
        findings: Vec::new(),
        individual_invalid: 0,
        coverage: CoverageStatus::NotRequested,
        repairs: Vec::new(),
    };
    let mut replacements = BTreeMap::new();
    let mut repaired_bytes = 0;
    let mut retained_repairs = Vec::new();
    let mut previously_seen: BTreeMap<_, (&str, Option<[f64; 4]>)> = BTreeMap::new();
    let mut duplicates_disclosed = BTreeSet::new();
    let mut coverage_applicable = !rows.is_empty();
    for (key, wkb) in rows {
        control.check_cancelled().map_err(problem)?;
        let Some(wkb) = wkb else {
            report.add(
                key,
                FindingCode::MissingGeometry,
                "The geometry is NULL",
                None,
            )?;
            coverage_applicable = false;
            continue;
        };
        let checked = ctx
            .feature(wkb, repair)
            .map_err(|e| problem(format!("Feature {key}: {e}")))?;
        let before = checked.before.as_ref();
        let extent = before.and_then(|facts| facts.extent);
        coverage_applicable &= checked.invalid.is_none()
            && before.is_some_and(|facts| {
                !facts.empty && matches!(facts.family.as_str(), "Polygon" | "MultiPolygon")
            });
        if before.is_some_and(|facts| facts.empty) {
            report.add(
                key,
                FindingCode::EmptyGeometry,
                "The geometry has no coordinates",
                None,
            )?;
        }
        if let Some((reason, location)) = checked.invalid {
            report.individual_invalid += 1;
            report.add(key, code(&reason), reason, location.or(extent))?;
        }
        let digest = Sha256::digest(wkb);
        if let Some((first_key, location)) = previously_seen.get(&digest) {
            if duplicates_disclosed.insert(*first_key) {
                report.add(
                    first_key,
                    FindingCode::DuplicateWkb,
                    format!("Identical geometry bytes also occur at {key}"),
                    *location,
                )?;
            }
            report.add(
                key,
                FindingCode::DuplicateWkb,
                format!("Identical geometry bytes also occur at {first_key}"),
                extent,
            )?;
        } else {
            previously_seen.insert(digest, (key.as_str(), extent));
        }
        if let Some((after, wkb)) = checked.repair {
            repaired_bytes += wkb.len();
            if repaired_bytes > MAX_BYTES {
                return Err(problem("Repaired geometry exceeds the 16 MiB run limit"));
            }
            retained_repairs.push(control.reserve_bytes(wkb.len() as u64).map_err(problem)?);
            replacements.insert(key.clone(), wkb);
            report.repairs.push(RepairChange {
                source_key: key.clone(),
                before: checked.before.ok_or_else(|| {
                    problem(format!("Feature {key} lacks measurable repair input"))
                })?,
                after,
            });
        }
    }
    if let Some(width) = gap_width {
        report.coverage = if !coverage_applicable {
            CoverageStatus::NotApplicable { reason:"Coverage requires a nonempty set of individually valid, nonempty polygons or multipolygons. Network connectivity is a separate analysis.".into() }
        } else {
            // Assemble a WKB GeometryCollection so GEOS owns only freshly
            // decoded members. Each embedded geometry has its own endian flag.
            let mut collection = Vec::with_capacity(bytes + 9);
            collection.push(1);
            collection.extend(7u32.to_le_bytes());
            collection.extend((rows.len() as u32).to_le_bytes());
            for (_, wkb) in rows {
                collection.extend_from_slice(
                    wkb.as_deref()
                        .ok_or_else(|| problem("Missing coverage geometry"))?,
                );
            }
            let edges = ctx.coverage(&collection, rows.len(), width)?;
            let mut valid = true;
            for ((key, _), edges) in rows.iter().zip(edges) {
                if let Some(extent) = edges.mismatch {
                    valid = false;
                    report.add(
                        key,
                        FindingCode::CoverageMismatch,
                        "Overlapping or mismatched polygon edges",
                        Some(extent),
                    )?;
                }
                if let Some(extent) = edges.gap {
                    valid = false;
                    report.add(
                        key,
                        FindingCode::CoverageNarrowGap,
                        format!("Coverage edge borders a gap within {width} source units"),
                        Some(extent),
                    )?;
                }
            }
            CoverageStatus::Checked {
                gap_width: width,
                valid,
            }
        };
    }
    control.check_cancelled().map_err(problem)?;
    Ok(CheckedGeometries {
        report,
        replacements,
    })
}

#[cfg(test)]
mod tests;
