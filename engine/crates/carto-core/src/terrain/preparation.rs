//! Durable elevation preparation policies. Runtime budgets and native handles
//! belong to carto-terrain/carto-data, never to these serialized descriptors.
use super::{
    ManagedTerrainFile, SourceRevision, TerrainLocation, TerrainProvenance, TerrainSourceId,
};
use crate::{Bbox, Crs};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum TerrainSampleType {
    UInt8,
    Int8,
    UInt16,
    Int16,
    UInt32,
    Int32,
    UInt64,
    Int64,
    Float32,
    Float64,
    /// RGB is decoded into metres before any numeric interpolation.
    #[serde(rename = "packed_rgb")]
    PackedRgb,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TerrainPreprocessing {
    pub resampling: TerrainResampling,
    pub void_fill: Option<BoundedIdwV1>,
}

/// Base samples only, Catmull–Rom with signed lobes, complete nonzero support,
/// centre validity, row-major f64 accumulation and one final f32 conversion.
/// A missing contributor invalidates the result; budgets instead return errors.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "algorithm", content = "parameters", rename_all = "snake_case")]
pub enum TerrainResampling {
    FootprintCubicV1(FootprintCubicV1),
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FootprintCubicV1 {
    /// Caps reject unsupported requests; they never truncate a kernel.
    pub max_axis_samples: u32,
    pub max_contributors: u64,
    /// Largest permitted centre/edge deviation from bilinear interpolation of
    /// the four mapped corners, measured per coordinate (L-infinity) in source
    /// pixels. Zero permits affine maps only.
    /// This is a fixed nine-point distortion check, not a proof of all interior
    /// extrema. Native preparation must also validate the operation/AOI domain.
    pub max_stencil_residual_px: f64,
}

/// Four-connected missing components; area counts full cells and radius is
/// half the full-cell bounding-box diagonal. Components touching the processing
/// domain edge remain missing. Each target uses original valid donors inside
/// its own circular radius, sorted by distance, then global row and column.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BoundedIdwV1 {
    pub max_hole_area_m2: f64,
    pub max_hole_radius_m: f64,
    pub search_radius_m: f64,
    pub power: f64,
    pub min_neighbors: u32,
    pub max_neighbors: u32,
}

/// Immutable preparation result. The source's original revision remains its
/// content identity; this manifest's hash adds ordered child/tile dependencies.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PreparedTerrainSource {
    pub dependency_manifest: ManagedTerrainFile,
    pub horizontal_operation: ResolvedHorizontalOperation,
    pub acquisition_zoom: Option<u8>,
}

/// Direction is processing XY -> source horizontal XY, traditional GIS axis
/// order, with no transformed Z and no PROJ network access. Operation text uses
/// resource basenames resolved against the verified resource list, never an
/// absolute user path or a credential-bearing URL.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ResolvedHorizontalOperation {
    pub source_crs: Crs,
    pub processing_crs: Crs,
    pub pipeline: String,
    pub area_of_interest_wgs84: Bbox,
    pub source_epoch: Option<f64>,
    pub processing_epoch: Option<f64>,
    pub proj_version: String,
    pub proj_db_sha256: String,
    pub grids: Vec<TerrainProjectionResource>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TerrainProjectionResource {
    pub name: String,
    pub sha256: String,
    /// None means a pinned bundled resource; Some is a package-managed resource.
    pub managed_file: Option<ManagedTerrainFile>,
}

/// Stored as a bounded, streamed managed JSON file, not inline project assets.
/// Parents precede children, and list order is the declared composition order.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TerrainDependencyManifest {
    pub version: u32,
    pub source_id: TerrainSourceId,
    pub root_revision: SourceRevision,
    pub members: Vec<TerrainDependency>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TerrainDependency {
    pub key: String,
    pub parent: Option<String>,
    /// Resolved original context, restricted to file/HTTPS/managed locations.
    pub location: TerrainLocation,
    pub tile: Option<TerrainTileAddress>,
    pub state: TerrainDependencyState,
    pub provenance: TerrainProvenance,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TerrainTileAddress {
    pub zoom: u8,
    pub x: u32,
    pub y: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum TerrainDependencyState {
    Present {
        revision: SourceRevision,
        /// An optional immutable acquired copy. Range-backed COGs can instead
        /// retain their verified strong remote validator and exact byte length.
        managed_file: Option<ManagedTerrainFile>,
    },
    Missing {
        /// The format permits 204/404; transport failures are never missing.
        /// The current CPL provider can verify 404, but rejects ambiguous empty
        /// 2xx responses rather than guessing that they were HTTP 204.
        http_status: u16,
    },
}

fn invalid(path: &str, message: &str) -> super::TerrainDiagnostic {
    super::TerrainDiagnostic {
        code: super::TerrainErrorCode::InvalidParameter,
        path: path.into(),
        message: message.into(),
    }
}
impl FootprintCubicV1 {
    pub fn validate(&self) -> Result<(), super::TerrainDiagnostic> {
        if self.max_axis_samples < 4
            || self.max_contributors < 16
            || !self.max_stencil_residual_px.is_finite()
            || self.max_stencil_residual_px < 0.0
        {
            return Err(invalid(
                "preprocessing.resampling",
                "cubic support caps must allow at least 4 samples per axis/16 contributors; stencil residual limit must be finite and nonnegative",
            ));
        }
        Ok(())
    }
}
impl BoundedIdwV1 {
    pub fn validate(&self) -> Result<(), super::TerrainDiagnostic> {
        if [
            self.max_hole_area_m2,
            self.max_hole_radius_m,
            self.search_radius_m,
            self.power,
        ]
        .iter()
        .any(|v| !v.is_finite() || *v <= 0.0)
            || !(self.max_hole_radius_m * 2.0).is_finite()
            || !(self.search_radius_m * self.search_radius_m).is_finite()
            || self.min_neighbors == 0
            || self.max_neighbors < self.min_neighbors
        {
            return Err(invalid(
                "preprocessing.void_fill",
                "IDW requires finite positive ground-unit bounds/power, representable radii and 1 <= min_neighbors <= max_neighbors",
            ));
        }
        Ok(())
    }
}
impl TerrainPreprocessing {
    pub fn validate(&self) -> Result<(), super::TerrainDiagnostic> {
        match &self.resampling {
            TerrainResampling::FootprintCubicV1(p) => p.validate()?,
        }
        if let Some(fill) = &self.void_fill {
            fill.validate()?;
        }
        Ok(())
    }
}
impl ResolvedHorizontalOperation {
    pub fn validate(&self) -> Result<(), super::TerrainDiagnostic> {
        use super::validation::{sha256, text};
        let unsafe_pipeline = self.pipeline.split_whitespace().any(|part| {
            part.split_once('=').is_some_and(|(_, value)| {
                value.contains('/')
                    || value.contains('\\')
                    || value.contains('?')
                    || value.contains('#')
            })
        });
        let aoi = self.area_of_interest_wgs84;
        if !text(&self.pipeline)
            || unsafe_pipeline
            || !text(&self.proj_version)
            || !sha256(&self.proj_db_sha256)
            || !aoi.is_valid()
            || aoi.min_x < -180.0
            || aoi.max_x > 180.0
            || aoi.min_y < -90.0
            || aoi.max_y > 90.0
            || [aoi.min_x, aoi.max_x, aoi.min_y, aoi.max_y]
                .iter()
                .any(|x| !x.is_finite())
            || self.source_epoch.is_some_and(|x| !x.is_finite())
            || self.processing_epoch.is_some_and(|x| !x.is_finite())
        {
            return Err(invalid(
                "preparation.horizontal_operation",
                "record a finite AOI, pinned PROJ database/version and credential-free operation using resource basenames",
            ));
        }
        let mut names = std::collections::BTreeSet::new();
        for grid in &self.grids {
            if !text(&grid.name)
                || grid.name.contains(['/', '\\'])
                || grid.name.starts_with('.')
                || !names.insert(&grid.name)
                || !sha256(&grid.sha256)
            {
                return Err(invalid(
                    "preparation.horizontal_operation.grids",
                    "projection resources need unique basenames and SHA-256 identities",
                ));
            }
            if let Some(file) = &grid.managed_file {
                file.validate()?;
                if !file.sha256.eq_ignore_ascii_case(&grid.sha256) {
                    return Err(invalid(
                        "preparation.horizontal_operation.grids",
                        "managed projection resource hash differs from the operation resource",
                    ));
                }
            }
        }
        Ok(())
    }
}
impl PreparedTerrainSource {
    pub fn validate(&self) -> Result<(), super::TerrainDiagnostic> {
        self.dependency_manifest.validate()?;
        self.horizontal_operation.validate()?;
        if self.acquisition_zoom.is_some_and(|z| z > 22) {
            return Err(invalid(
                "preparation.acquisition_zoom",
                "terrain tile acquisition zoom must be at most 22",
            ));
        }
        Ok(())
    }
}
impl TerrainDependencyManifest {
    pub fn validate(&self) -> Result<(), super::TerrainDiagnostic> {
        use super::validation::{local_file, safe_https, sha256, text};
        let revision_valid = |revision: &SourceRevision| match revision {
            SourceRevision::Sha256 { value } => sha256(value),
            SourceRevision::Remote {
                etag,
                content_length,
                last_modified,
            } => {
                text(etag)
                    && !etag.starts_with("W/")
                    && *content_length > 0
                    && last_modified.as_ref().is_none_or(|s| text(s))
            }
        };
        if self.version != 1 || !revision_valid(&self.root_revision) {
            return Err(invalid(
                "dependencies",
                "unsupported manifest version or invalid root content revision",
            ));
        }
        let mut keys = std::collections::BTreeSet::new();
        for member in &self.members {
            let location_valid = match &member.location {
                TerrainLocation::LinkedFile { path } => local_file(path),
                TerrainLocation::Https { url } => safe_https(url),
                TerrainLocation::Managed { file } => file.validate().is_ok(),
                _ => false,
            };
            if !text(&member.key)
                || !location_valid
                || member.parent.as_ref().is_some_and(|p| !keys.contains(p))
                || !keys.insert(member.key.clone())
                || member
                    .provenance
                    .source_url
                    .as_ref()
                    .is_some_and(|u| !safe_https(u))
                || member.tile.is_some_and(|t| {
                    t.zoom > 22 || t.x >= (1u32 << t.zoom) || t.y >= (1u32 << t.zoom)
                })
            {
                return Err(invalid(
                    "dependencies.members",
                    "dependency members need unique ordered keys, earlier parents, safe resolved locations and valid XYZ addresses",
                ));
            }
            match &member.state {
                TerrainDependencyState::Present {
                    revision,
                    managed_file,
                } => {
                    if !revision_valid(revision) {
                        return Err(invalid(
                            "dependencies.members.revision",
                            "dependency content identity must be a hash or strong remote validator",
                        ));
                    }
                    if let Some(file) = managed_file {
                        file.validate()?;
                        if let SourceRevision::Sha256 { value } = revision
                            && !file.sha256.eq_ignore_ascii_case(value)
                        {
                            return Err(invalid(
                                "dependencies.members",
                                "acquired dependency hash differs from its content revision",
                            ));
                        }
                    }
                }
                TerrainDependencyState::Missing {
                    http_status: 204 | 404,
                } => {}
                TerrainDependencyState::Missing { .. } => {
                    return Err(invalid(
                        "dependencies.members",
                        "only HTTP 204/404 records an immutable missing tile",
                    ));
                }
            }
        }
        Ok(())
    }
}
