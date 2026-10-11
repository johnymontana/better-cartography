use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{Bbox, Crs, RasterSource};

pub const TERRAIN_VERSION: u32 = 1;
pub const PIPELINE_VERSION: u32 = 1;
pub const PRESET_VERSION: u32 = 1;

fn version<'de, D: serde::Deserializer<'de>>(d: D) -> Result<u32, D::Error> {
    let value = u32::deserialize(d)?;
    if value != 1 {
        return Err(serde::de::Error::custom(format!(
            "unsupported terrain format version {value}; supported version is 1"
        )));
    }
    Ok(value)
}

macro_rules! id {
    ($name:ident) => {
        #[derive(
            Debug,
            Clone,
            Copy,
            PartialEq,
            Eq,
            PartialOrd,
            Ord,
            Hash,
            Serialize,
            Deserialize,
            schemars::JsonSchema,
        )]
        #[serde(transparent)]
        pub struct $name(pub Uuid);
        impl $name {
            pub fn new() -> Self {
                Self(Uuid::new_v4())
            }
        }
        impl Default for $name {
            fn default() -> Self {
                Self::new()
            }
        }
    };
}
id!(TerrainSourceId);
id!(TerrainNodeId);

/// Large durable data stays in managed files. A snapshot retains those files
/// until all current/history/export references are released; caches do not own them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ManagedTerrainFile {
    /// Relative to the project package, beneath `assets/terrain/`.
    pub path: String,
    pub sha256: String,
    pub bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum TerrainLocation {
    LinkedFile {
        path: String,
    },
    /// No user info, query or fragment. Credentials belong to an ephemeral
    /// resolver outside the document. Preparation may resolve signed URLs there.
    Https {
        url: String,
    },
    Managed {
        file: ManagedTerrainFile,
    },
    TerrainTiles {
        template: String,
        encoding: TerrainEncoding,
        min_zoom: u8,
        max_zoom: u8,
        tile_size: u32,
    },
    /// Preserves unsupported legacy source parameters without treating imagery
    /// as elevation. Must be explicitly resolved before computation.
    LegacyRaster {
        source: RasterSource,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TerrainEncoding {
    Terrarium,
    MapboxTerrainRgb,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SourceRevision {
    Sha256 {
        value: String,
    },
    Remote {
        etag: String,
        content_length: u64,
        last_modified: Option<String>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum VerticalUnit {
    Metres,
    InternationalFeet,
    UsSurveyFeet,
    Unknown,
}
impl VerticalUnit {
    pub fn metres_per_unit(self) -> Option<f64> {
        match self {
            Self::Metres => Some(1.0),
            Self::InternationalFeet => Some(0.3048),
            Self::UsSurveyFeet => Some(1200.0 / 3937.0),
            Self::Unknown => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum VerticalReference {
    Unknown,
    Named { name: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum TerrainNodata {
    None,
    Value(f64),
    Nan,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TerrainBand {
    /// One-based source band. Decode packed RGB before resampling, independently
    /// of this numeric-band path. Compare raw nodata before scale/offset.
    pub band: u32,
    pub scale: f64,
    pub offset: f64,
    pub nodata: TerrainNodata,
    /// Physical metres = (raw * scale + offset) * metres_per_unit.
    pub vertical_unit: VerticalUnit,
    /// Unit conversion never transforms a vertical datum.
    pub vertical_reference: VerticalReference,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TerrainAssumption {
    pub field: String,
    pub value: String,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TerrainProvenance {
    pub dataset: String,
    pub provider: String,
    pub license: String,
    pub attribution: String,
    pub source_url: Option<String>,
    pub acquired_at: Option<String>,
    pub assumptions: Vec<TerrainAssumption>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TerrainSource {
    pub id: TerrainSourceId,
    pub location: TerrainLocation,
    /// Unresolved legacy metadata is preserved but cannot be computed.
    pub revision: Option<SourceRevision>,
    pub horizontal_crs: Option<Crs>,
    /// Source pixel-corner affine: [x0, dx, rx, y0, ry, dy].
    pub geo_transform: Option<[f64; 6]>,
    pub size: Option<[u64; 2]>,
    pub band: TerrainBand,
    pub provenance: TerrainProvenance,
}

/// Grid north is -row; X is +column. Origin is the upper-left pixel CORNER.
/// Centres are origin + [(column + .5)*resolution, -(row + .5)*resolution].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ProcessingGrid {
    pub crs: Crs,
    pub origin: [f64; 2],
    pub resolution_m: f64,
    pub width: u64,
    pub height: u64,
}
impl ProcessingGrid {
    pub(super) fn extent_unchecked(&self) -> Bbox {
        Bbox::new(
            self.origin[0],
            self.origin[1] - self.height as f64 * self.resolution_m,
            self.origin[0] + self.width as f64 * self.resolution_m,
            self.origin[1],
        )
    }
    pub(super) fn center_unchecked(&self, column: i64, row: i64) -> [f64; 2] {
        [
            self.origin[0] + (column as f64 + 0.5) * self.resolution_m,
            self.origin[1] - (row as f64 + 0.5) * self.resolution_m,
        ]
    }
}

/// Integer tile address in the fixed processing grid, including any requested
/// halo. Negative origins represent off-grid support; validity handles the edge.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct GridWindow {
    pub x: i64,
    pub y: i64,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum ProcessingSelection {
    /// Only the bounded, single-zone AOI described by `suggest_processing_crs`.
    AutoUtm { aoi_wgs84: Bbox },
    /// The provider must inspect this CRS and its transform domain before work.
    Explicit,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TerrainProcessing {
    pub grid: ProcessingGrid,
    pub selection: ProcessingSelection,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TerrainValueType {
    Elevation,
    ScalarShade,
    Mask,
    Color,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "input", rename_all = "snake_case")]
pub enum TerrainInput {
    /// Original decoded, metre-valued, ordered source mosaic. Never a shade.
    OriginalElevation,
    Node {
        id: TerrainNodeId,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct WeightedShade {
    pub input: TerrainInput,
    pub weight: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ClassicAlgorithm {
    HornLambertV1,
    LegacyHornLambertV0,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MultidirectionalAlgorithm {
    MarkV1,
    LegacyEqualFourV0,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TerrainBlend {
    Normal,
    Multiply,
    Screen,
    Overlay,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TerrainTintStop {
    pub elevation_m: f64,
    /// Durable UI color is unpremultiplied sRGB [0,1]. TintV1 converts to
    /// linear sRGB, interpolates there, and produces premultiplied float RGBA.
    pub srgb: [f64; 4],
}

/// Variant/version names identify exact math, not a runtime function registry.
/// New algorithms extend this enum and its validation/typed-input declarations.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum TerrainOperation {
    GaussianV1 {
        elevation: TerrainInput,
        sigma_m: f64,
        truncate_sigma: f64,
    },
    Classic {
        elevation: TerrainInput,
        algorithm: ClassicAlgorithm,
        azimuth_deg: f64,
        altitude_deg: f64,
        z_factor: f64,
    },
    Multidirectional {
        elevation: TerrainInput,
        algorithm: MultidirectionalAlgorithm,
        altitude_deg: f64,
        z_factor: f64,
    },
    CombineShadeV1 {
        inputs: Vec<WeightedShade>,
    },
    AerialPerspectiveV1 {
        shade: TerrainInput,
        elevation: TerrainInput,
        range_m: [f64; 2],
        strength: f64,
        brightness: f64,
    },
    /// Piecewise-linear, endpoint-clamped scalar mapping.
    CurveV1 {
        shade: TerrainInput,
        points: Vec<[f64; 2]>,
    },
    ElevationMaskV1 {
        elevation: TerrainInput,
        range_m: [f64; 2],
    },
    /// Linear-light interpolation (or lower-stop step), endpoint clamping.
    TintV1 {
        elevation: TerrainInput,
        stops: Vec<TerrainTintStop>,
        stepped: bool,
        reference_m: f64,
    },
    ShadeToColorV1 {
        shade: TerrainInput,
    },
    BlendV1 {
        bottom: TerrainInput,
        top: TerrainInput,
        mask: Option<TerrainInput>,
        mode: TerrainBlend,
        opacity: f64,
    },
    /// Old parameters had no implemented execution semantics. Preserve them,
    /// but require an explicit user resolution; never silently invent an image.
    LegacyUnresolved {
        parameters: super::LegacyTerrainNode,
        input: TerrainInput,
    },
    /// Retains an ambiguous/empty legacy sequence without inventing typed wiring.
    LegacyUnresolvedPipeline {
        pipeline: super::LegacyTerrainPipeline,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TerrainNode {
    pub id: TerrainNodeId,
    pub enabled: bool,
    /// A disabled type-changing node needs an explicit, correctly typed bypass.
    pub bypass: Option<TerrainInput>,
    pub operation: TerrainOperation,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TerrainPipeline {
    #[serde(deserialize_with = "version")]
    #[schemars(range(min = 1, max = 1))]
    pub version: u32,
    pub nodes: Vec<TerrainNode>,
    pub output: TerrainInput,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TerrainPreset {
    #[serde(deserialize_with = "version")]
    #[schemars(range(min = 1, max = 1))]
    pub version: u32,
    pub id: String,
    pub revision: u32,
    pub pipeline: TerrainPipeline,
    pub map_scale_denominator: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TerrainDocument {
    #[serde(deserialize_with = "version")]
    #[schemars(range(min = 1, max = 1))]
    pub version: u32,
    /// Last valid source wins; ordering is durable, not completion order.
    pub sources: Vec<TerrainSource>,
    /// Missing only in an unresolved legacy import, never a runtime default.
    pub processing: Option<TerrainProcessing>,
    pub map_scale_denominator: Option<f64>,
    pub pipeline: TerrainPipeline,
    pub managed_files: Vec<ManagedTerrainFile>,
    pub legacy_notes: Vec<String>,
    /// Original v1 parameters, retained verbatim while processing is unresolved.
    pub legacy: Option<super::LegacyTerrainPipeline>,
}

/// Runtime tile values are row-major. Validity is explicit, never inferred from
/// zero, negative height, black color, alpha, or a floating-point sentinel.
/// Algorithms may fill missing elevation in a separate preprocessing step;
/// `valid` is the current computational support; `filled` must be a subset
/// and records synthesized values. Original support is `valid && !filled`.
#[derive(Debug, Clone, PartialEq)]
pub struct TerrainTile {
    pub window: GridWindow,
    pub values: TerrainValues,
    pub valid: Vec<bool>,
    pub filled: Vec<bool>,
}
#[derive(Debug, Clone, PartialEq)]
pub enum TerrainValues {
    Elevation(Vec<f32>),
    ScalarShade(Vec<f32>),
    Mask(Vec<f32>),
    /// Linear-sRGB premultiplied RGBA; all components lie in [0,1], RGB <= A.
    Color(Vec<[f32; 4]>),
}

/// Cache quality is explicit, not inferred from viewport zoom or output DPI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TerrainQuality {
    Preview,
    Final,
}

/// Prepared edits carry expected state so a background result cannot overwrite
/// intervening edits. #311 implements its single Command apply/revert path.
/// File ownership is retained by both states until history releases the edit.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TerrainEdit {
    pub layer: crate::LayerId,
    pub expected: TerrainDocument,
    pub replacement: TerrainDocument,
}
