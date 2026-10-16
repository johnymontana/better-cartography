//! Facts observed during import, distinct from later layer state (#605).
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "code", rename_all = "snake_case")]
pub enum ImportWarning {
    /// The source supplied no usable CRS; this fallback was actually applied.
    AssumedCrs {
        crs: String,
    },
    /// A standalone table import did not choose a projection for this source.
    MissingSourceCrs,
    /// Invalid geometry was retained, not repaired or dropped.
    InvalidGeometriesRetained {
        count: u64,
    },
    NullGeometriesRetained {
        count: u64,
    },
    EmptyGeometriesRetained {
        count: u64,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportedGeometryFacts {
    pub retained_rows: u64,
    pub invalid_geometries: u64,
    pub null_geometries: u64,
    pub empty_geometries: u64,
    /// Unknown: ST_Read/read_parquet do not supply a trustworthy skipped-source
    /// feature count. Retained invalid/null/empty counts are not dropped counts.
    pub dropped_source_features: Option<u64>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportDiagnostics {
    pub warnings: Vec<ImportWarning>,
    /// CRS reported by the geometry type or source driver. GeoJSON's format
    /// default is a reported CRS; an absent .prj may leave this unknown.
    pub source_crs: Option<String>,
    pub source_crs_omitted: bool,
    /// Set only when a document import actually chose a layer projection.
    pub applied_crs: Option<String>,
    pub applied_crs_omitted: bool,
    pub geometry: Option<ImportedGeometryFacts>,
}

impl ImportDiagnostics {
    /// Diagnostic strings are bounded independently of the full CRS used by
    /// engine projection. Omission is explicit, never an assumed alternative.
    pub fn record_source_crs(&mut self, crs: Option<&str>) {
        self.source_crs_omitted = crs.is_some_and(|value| value.len() > 8192);
        self.source_crs = crs.filter(|value| value.len() <= 8192).map(str::to_owned);
    }
    pub fn apply_document_crs(&mut self, crs: String, assumed: bool) {
        self.applied_crs_omitted = crs.len() > 8192;
        self.applied_crs = (!self.applied_crs_omitted).then(|| crs.clone());
        self.warnings
            .retain(|warning| !matches!(warning, ImportWarning::MissingSourceCrs));
        if assumed {
            self.warnings.push(ImportWarning::AssumedCrs { crs });
        }
    }
}
