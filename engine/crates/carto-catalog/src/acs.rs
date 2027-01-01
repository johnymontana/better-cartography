//! Public metadata cached from the Census Bureau 2024 ACS five-year
//! B01003 and B01001 groups. No account, request or estimate cache here.

use crate::{CatalogError, census};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const HOST: &str = "api.census.gov";
pub const PROFILE: &str = "census-acs";
pub const LIMIT: usize = 2 << 20;
pub const NOTICE: &str = "This product uses the Census Bureau Data API but is not endorsed or certified by the Census Bureau.";
pub const CREDIT: &str = "U.S. Census Bureau, 2020–2024 American Community Survey 5-year estimates";
pub const TOTAL: &str = "B01003_001E";
pub const DENOMINATOR: &str = "B01001_001E";

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct AcsRequest {
    pub boundary_id: String,
    pub estimate: String,
    pub denominator: Option<String>,
    pub comparison_end_year: Option<u16>,
}

#[derive(Debug, Clone, Serialize, JsonSchema, PartialEq, Eq)]
pub struct AcsVariable {
    pub label: &'static str,
    pub estimate: String,
    pub margin: String,
    pub estimate_annotation: String,
    pub margin_annotation: String,
}

impl AcsVariable {
    fn new(id: &'static str, label: &'static str) -> Self {
        let base = id.strip_suffix('E').unwrap();
        Self {
            label,
            estimate: id.into(),
            margin: format!("{base}M"),
            estimate_annotation: format!("{base}EA"),
            margin_annotation: format!("{base}MA"),
        }
    }

    pub fn fields(&self) -> [&str; 4] {
        [
            &self.estimate,
            &self.margin,
            &self.estimate_annotation,
            &self.margin_annotation,
        ]
    }
}

#[derive(Debug, Clone, Serialize, JsonSchema, PartialEq, Eq)]
pub struct AcsPlan {
    pub request: AcsRequest,
    pub level: String,
    pub vintage: u16,
    pub key: String,
    pub alternatives: Vec<AcsVariable>,
    pub variable: AcsVariable,
    pub denominator: Option<AcsVariable>,
    pub overlaps: bool,
    pub period: &'static str,
    pub credit: &'static str,
    pub notice: &'static str,
    pub uncertainty: &'static str,
    pub disclosure: String,
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct AcsTarget {
    pub layer_id: String,
    pub name: String,
}
#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct AcsStatus {
    pub plan: AcsPlan,
    pub boundaries: Vec<AcsTarget>,
    pub connected: bool,
    pub join: Option<AcsCounts>,
    pub next: String,
}

#[derive(Clone, Debug, Default, Serialize, JsonSchema, PartialEq, Eq)]
pub struct AcsCounts {
    pub matched: usize,
    pub duplicate_boundaries: usize,
    pub duplicate_estimates: usize,
    pub unmatched_boundaries: usize,
    pub unmatched_estimates: usize,
    pub suppressed: usize,
    pub missing: usize,
    pub zero: usize,
    pub zero_denominator: usize,
    pub usable: usize,
    pub unavailable_margin: usize,
}

fn invalid(message: &str) -> CatalogError {
    CatalogError::InvalidRequest(message.into())
}

/// Keep boundary search and join validation on the same published vintage.
pub(crate) fn compatible_boundary(archive: &census::Archive) -> bool {
    archive.vintage == 2024 && archive.product != "tiger"
}

pub fn plan(request: AcsRequest) -> Result<AcsPlan, CatalogError> {
    let archive = census::archive(&request.boundary_id)
        .ok_or_else(|| invalid("Choose a Census state or county boundary for the ACS join."))?;
    if !compatible_boundary(archive) {
        return Err(invalid(
            "Use 2024 Census cartographic boundaries. Different vintages need a reviewed crosswalk.",
        ));
    }
    let alternatives = vec![
        AcsVariable::new(TOTAL, "Total population"),
        AcsVariable::new("B01001_002E", "Male population"),
        AcsVariable::new("B01001_026E", "Female population"),
    ];
    let variable = alternatives
        .iter()
        .find(|v| v.estimate == request.estimate)
        .ok_or_else(|| invalid("Choose a listed ACS estimate, not a margin or annotation."))?
        .clone();
    let denominator = match request.denominator.as_deref() {
        None => None,
        Some(DENOMINATOR) if request.estimate != TOTAL => Some(AcsVariable::new(
            DENOMINATOR,
            "Total population by sex and age",
        )),
        _ => {
            return Err(invalid(
                "Choose counts or a B01001 share of total population (B01001_001E).",
            ));
        }
    };
    if request
        .comparison_end_year
        .is_some_and(|end| !(2009..=2024).contains(&end))
    {
        return Err(invalid(
            "Choose a published ACS five-year period ending in 2009–2024.",
        ));
    }
    Ok(AcsPlan {
        level: archive.level.clone(),
        vintage: archive.vintage,
        key: if archive.level == "county" {
            "GEOID · state + county, 5-digit text (01001)"
        } else {
            "GEOID · state, 2-digit text (01)"
        }
        .into(),
        overlaps: request.comparison_end_year.is_some_and(|end| end >= 2020),
        period: "2020–2024",
        credit: CREDIT,
        notice: NOTICE,
        uncertainty: if denominator.is_some() {
            "Approximate 90% margin in percentage points. Uses the ACS proportion formula, or the ratio formula when its radicand is negative. No share for a zero or unavailable denominator."
        } else {
            "90% margin in people. ***** means a controlled estimate, N means suppressed. Missing margins stay blank. A zero estimate is a value."
        },
        disclosure: format!(
            "One HTTPS request to {HOST} sends the Census API key, 2024 variable IDs and a national {} query. No map extent or project data. Maximum response 2 MiB. Only matching values are joined.",
            archive.level
        ),
        alternatives,
        variable,
        denominator,
        request,
    })
}

impl AcsPlan {
    pub fn fields(&self) -> Vec<&str> {
        std::iter::once(&self.variable)
            .chain(&self.denominator)
            .flat_map(AcsVariable::fields)
            .collect()
    }
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Estimate {
    pub value: Option<u32>,
    pub margin: Option<u32>,
    pub annotation: Option<String>,
    pub margin_annotation: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Record {
    pub geoid: String,
    pub estimate: Estimate,
    pub base: Option<Estimate>,
    pub status: &'static str,
    pub mapped: Option<f64>,
    pub uncertainty: Option<f64>,
}

fn malformed() -> CatalogError {
    invalid(
        "The ACS response has unexpected fields, geography, annotations or values. Nothing was joined.",
    )
}

fn code(value: &Value, width: usize) -> Result<&str, CatalogError> {
    value
        .as_str()
        .filter(|s| s.len() == width && s.bytes().all(|v| v.is_ascii_digit()))
        .ok_or_else(malformed)
}

// Census notes on ACS estimate and annotation values. Do not convert a
// sentinel, suppression or missing margin to a numerical zero. Fail closed
// on an unrecognized annotation rather than retaining service diagnostics.
fn measure(
    value: &Value,
    annotation: &Value,
    margin: bool,
) -> Result<(Option<u32>, Option<String>), CatalogError> {
    let flag = if annotation.is_null() {
        ""
    } else {
        annotation.as_str().ok_or_else(malformed)?
    };
    if !matches!(flag, "" | "N" | "(X)")
        && !(if margin {
            matches!(flag, "**" | "***" | "*****")
        } else {
            flag == "-"
        })
    {
        return Err(malformed());
    }
    let raw = if value.is_null() || value.as_str() == Some("") {
        None
    } else {
        Some(
            value
                .as_i64()
                .or_else(|| value.as_str()?.parse().ok())
                .ok_or_else(malformed)?,
        )
    };
    let sentinel = match raw {
        Some(-999999999) => "N",
        Some(-888888888) => "(X)",
        Some(-666666666) if !margin => "-",
        Some(-222222222) if margin => "**",
        Some(-333333333) if margin => "***",
        Some(-555555555) if margin => "*****",
        Some(x) if !(0..=1_000_000_000).contains(&x) => return Err(malformed()),
        _ => "",
    };
    if !flag.is_empty() && !sentinel.is_empty() && flag != sentinel {
        return Err(malformed());
    }
    let flag = if flag.is_empty() { sentinel } else { flag };
    if !flag.is_empty() {
        Ok((None, Some(flag.into())))
    } else {
        Ok((raw.map(|n| n as u32), None))
    }
}

impl Estimate {
    fn parse(row: &[Value]) -> Result<Self, CatalogError> {
        let (value, annotation) = measure(&row[0], &row[2], false)?;
        let (margin, margin_annotation) = measure(&row[1], &row[3], true)?;
        Ok(Self {
            value,
            annotation,
            margin,
            margin_annotation,
        })
    }
}

impl Record {
    fn new(
        geoid: String,
        estimate: Estimate,
        base: Option<Estimate>,
    ) -> Result<Self, CatalogError> {
        let suppressed = std::iter::once(&estimate)
            .chain(&base)
            .any(|e| e.annotation.as_deref() == Some("N"));
        let (mapped, uncertainty) = match (&base, estimate.value) {
            (None, Some(n)) => (Some(f64::from(n)), estimate.margin.map(f64::from)),
            (Some(d), Some(n)) if d.value.is_some_and(|v| v > 0) => {
                let total = f64::from(d.value.unwrap());
                let share = f64::from(n) / total;
                if share > 1. {
                    return Err(malformed());
                }
                let margin = estimate.margin.zip(d.margin).map(|(nm, dm)| {
                    let a = f64::from(nm).powi(2);
                    let b = (share * f64::from(dm)).powi(2);
                    let variance = if a >= b { a - b } else { a + b };
                    100. * variance.sqrt() / total
                });
                (Some(100. * share), margin)
            }
            _ => (None, None),
        };
        let status = if suppressed {
            "suppressed"
        } else if base.as_ref().is_some_and(|d| d.value == Some(0)) {
            "zero_denominator"
        } else if mapped.is_none() {
            "missing"
        } else if mapped == Some(0.) {
            "zero"
        } else {
            "estimate"
        };
        Ok(Self {
            geoid,
            estimate,
            base,
            status,
            mapped,
            uncertainty,
        })
    }
}

/// Only the fixed, ordered Census API header is accepted. GEOID components
/// must arrive as strings. Leave duplicates in place for the review counts.
pub fn parse(plan: &AcsPlan, bytes: &[u8]) -> Result<Vec<Record>, CatalogError> {
    if bytes.len() > LIMIT {
        return Err(malformed());
    }
    let rows: Vec<Vec<Value>> = serde_json::from_slice(bytes).map_err(|_| malformed())?;
    let county = plan.level == "county";
    let mut fields = plan.fields();
    let geo = fields.len();
    fields.push("state");
    if county {
        fields.push("county");
    }
    if rows.len() < 2 || rows.len() > 4097 || rows[0] != fields {
        return Err(malformed());
    }
    rows[1..]
        .iter()
        .map(|row| {
            if row.len() != fields.len() {
                return Err(malformed());
            }
            let mut geoid = code(&row[geo], 2)?.to_owned();
            if county {
                geoid.push_str(code(&row[geo + 1], 3)?);
            }
            let estimate = Estimate::parse(row)?;
            let base = plan
                .denominator
                .as_ref()
                .map(|_| Estimate::parse(&row[4..]))
                .transpose()?;
            Record::new(geoid, estimate, base)
        })
        .collect()
}

/// Simulated records for explicit, offline practice. Never an API fallback.
pub const EXAMPLE: &[u8] = include_bytes!("../assets/acs-example.json");

#[cfg(test)]
mod tests {
    use super::*;
    fn request() -> AcsRequest {
        AcsRequest {
            boundary_id: "census.county-2024-20m".into(),
            estimate: TOTAL.into(),
            denominator: None,
            comparison_end_year: Some(2022),
        }
    }

    #[test]
    fn acs_role_filters_before_paging_and_matches_preflight() {
        let catalog = crate::Catalog::bundled();
        let mut query: crate::SearchRequest = serde_json::from_value(serde_json::json!({
            "filters": {"role": "acs"}, "limit": 2
        }))
        .unwrap();
        let mut ids = std::collections::BTreeSet::new();
        for _ in 0..3 {
            let page = catalog.search(&query, None).unwrap();
            assert_eq!(page.total, 6);
            assert_eq!(page.hits.len(), 2);
            for hit in page.hits {
                assert!(ids.insert(hit.dataset_id.clone()));
                let p = plan(AcsRequest {
                    boundary_id: hit.dataset_id,
                    ..request()
                })
                .unwrap();
                assert_eq!(p.vintage, 2024);
            }
            query.cursor = page.next_cursor;
        }
        assert!(query.cursor.is_none());
        assert!(ids.contains("census.county-2024-20m"));
        assert!(ids.contains("census.state-2024-5m"));
        query.filters.provider = Some("natural-earth".into());
        assert_eq!(catalog.search(&query, None).unwrap().total, 0);
    }

    #[test]
    fn acs_metadata_is_offline_and_crosswalks_are_explicit() {
        let p = plan(request()).unwrap();
        assert!(p.overlaps);
        assert_eq!(
            p.fields(),
            ["B01003_001E", "B01003_001M", "B01003_001EA", "B01003_001MA"]
        );
        assert!(
            !plan(AcsRequest {
                comparison_end_year: Some(2019),
                ..request()
            })
            .unwrap()
            .overlaps
        );
        for boundary_id in [
            "census.county-2025-20m",
            "census.county-2024-tiger",
            "?key=secret",
        ] {
            assert!(
                !plan(AcsRequest {
                    boundary_id: boundary_id.into(),
                    ..request()
                })
                .unwrap_err()
                .to_string()
                .contains("secret")
            );
        }
        assert!(
            plan(AcsRequest {
                denominator: Some(DENOMINATOR.into()),
                ..request()
            })
            .is_err()
        );
        let state = plan(AcsRequest {
            boundary_id: "census.state-2024-20m".into(),
            ..request()
        })
        .unwrap();
        assert!(parse(&state, EXAMPLE).is_err());
    }

    #[test]
    fn acs_keeps_leading_zero_annotations_and_zero_estimates() {
        let p = plan(request()).unwrap();
        let records = parse(&p, EXAMPLE).unwrap();
        assert_eq!(records[0].geoid, "01001");
        assert_eq!(records[0].uncertainty, Some(840.));
        assert_eq!(records[1].mapped, Some(0.));
        assert_eq!(records[2].status, "suppressed");
        assert_eq!(records[3].status, "missing");
        assert_eq!(
            records[4].estimate.margin_annotation.as_deref(),
            Some("*****")
        );
        assert_eq!(records[4].mapped, Some(19102.));
        assert_eq!(records[4].uncertainty, None);
        for invalid in [
            serde_json::json!(1),
            serde_json::json!("1"),
            serde_json::json!("?token=secret"),
        ] {
            let mut data: Value = serde_json::from_slice(EXAMPLE).unwrap();
            data[1][4] = invalid;
            assert!(
                !parse(&p, &serde_json::to_vec(&data).unwrap())
                    .unwrap_err()
                    .to_string()
                    .contains("secret")
            );
        }
        let err = parse(&p, br#"{"diagnostic":"key=secret"}"#).unwrap_err();
        assert!(!err.to_string().contains("secret"));
    }

    #[test]
    fn acs_proportions_use_both_margins_and_handle_zero_denominators() {
        let p = plan(AcsRequest {
            estimate: "B01001_026E".into(),
            denominator: Some(DENOMINATOR.into()),
            ..request()
        })
        .unwrap();
        let mut fields = p.fields();
        fields.extend(["state", "county"]);
        let data = serde_json::json!([
            fields,
            ["50", "5", null, null, "100", "6", null, null, "01", "001"],
            ["0", "1", null, null, "0", "1", null, null, "01", "003"],
            ["50", "1", null, null, "100", "6", null, null, "01", "005"]
        ]);
        let r = parse(&p, &serde_json::to_vec(&data).unwrap()).unwrap();
        assert_eq!(r[0].mapped, Some(50.));
        assert_eq!(r[0].uncertainty, Some(4.));
        assert_eq!(r[1].status, "zero_denominator");
        assert_eq!(r[1].mapped, None);
        assert!((r[2].uncertainty.unwrap() - 10f64.sqrt()).abs() < 1e-10);
    }
}
