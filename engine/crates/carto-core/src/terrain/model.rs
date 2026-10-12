use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{Bbox, Crs, RasterSource};

pub const TERRAIN_VERSION: u32 = 3;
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
    /// Decimal strings on the wire avoid loss in clients with float JSON numbers.
    Int64(
        #[serde(with = "signed_decimal")]
        #[schemars(with = "String")]
        i64,
    ),
    #[serde(rename = "uint64")]
    UInt64(
        #[serde(with = "unsigned_decimal")]
        #[schemars(with = "String")]
        u64,
    ),
}

macro_rules! decimal_serde {
    ($module:ident, $ty:ty) => {
        mod $module {
            use serde::{Deserialize, Deserializer, Serializer};
            pub fn serialize<S: Serializer>(value: &$ty, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.serialize_str(&value.to_string())
            }
            pub fn deserialize<'de, D: Deserializer<'de>>(
                deserializer: D,
            ) -> Result<$ty, D::Error> {
                let text = String::deserialize(deserializer)?;
                let value = text.parse::<$ty>().map_err(serde::de::Error::custom)?;
                if value.to_string() != text {
                    return Err(serde::de::Error::custom(
                        "integer nodata must use canonical decimal text",
                    ));
                }
                Ok(value)
            }
        }
    };
}
decimal_serde!(signed_decimal, i64);
decimal_serde!(unsigned_decimal, u64);

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TerrainBand {
    /// One-based source band. Decode packed RGB before resampling, independently
    /// of this numeric-band path. Compare raw nodata before scale/offset.
    pub band: u32,
    /// None preserves unprepared v1 metadata; execution requires inspection.
    #[serde(default)]
    pub sample_type: Option<super::TerrainSampleType>,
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
    #[serde(default)]
    pub preparation: Option<super::PreparedTerrainSource>,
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
    /// Physical slope in degrees, independent of shading exaggeration.
    SlopeDegrees,
    /// Downhill bearing clockwise from grid north; flat aspect is invalid.
    AspectDegrees,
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

/// Fuzzy set operations on valid coverage, independent of color alpha.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TerrainMaskCombine {
    Union,
    Intersection,
    Subtract,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TerrainTintStop {
    /// Metres relative to TintV1.reference_m; never an implicit vertical datum.
    pub elevation_m: f64,
    /// Durable UI color is unpremultiplied sRGB [0,1]. TintV1 converts to
    /// linear sRGB and premultiplies each stop before interpolating RGBA.
    pub srgb: [f64; 4],
}

/// Aspect bearings are clockwise from processing-grid north, in [0,360).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TerrainAspectRange {
    FullCircle,
    Sector { start_deg: f64, end_deg: f64 },
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TerrainFlatAspect {
    Exclude,
    Include,
}

/// Stored ground-unit ray schedule. Preview samples must be an exact subset of
/// Final samples; both qualities use the same finite physical radius.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TerrainHorizonSamplingV1 {
    pub directions: u16,
    pub sample_spacing_m: f64,
}

/// Variant/version names identify exact math, not a runtime function registry.
/// New algorithms extend this enum and its validation/typed-input declarations.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum TerrainOperation {
    /// Finite square bilateral support; spatial and elevation sigmas in metres.
    BilateralV1 {
        elevation: TerrainInput,
        spatial_sigma_m: f64,
        range_sigma_m: f64,
        truncate_sigma: f64,
    },
    /// Four-neighbor reciprocal-conductivity diffusion, with physical diffusion
    /// length and a dimensionless (metres/metre) gradient threshold.
    PeronaMalikV1 {
        elevation: TerrainInput,
        diffusion_sigma_m: f64,
        gradient_threshold: f64,
    },
    /// Clamped interpolation in log stored map-scale denominator, not zoom/DPI.
    ScaleBlendShadeV1 {
        fine: TerrainInput,
        coarse: TerrainInput,
        scale_anchors: [f64; 2],
    },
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
    /// Strict complete 3x3 support. Physical degrees, no z-factor.
    SlopeDegreesV1 {
        elevation: TerrainInput,
    },
    /// Strict support, with an undefined (invalid) bearing on exactly flat cells.
    AspectDegreesV1 {
        elevation: TerrainInput,
    },
    /// Bounded, signed one-sided quadratic-structure light adjustment.
    /// An application-specific approximation, not Brassel algorithm parity.
    LocalCurvatureLightV1 {
        elevation: TerrainInput,
        radius_m: f64,
        curvature_scale_per_m: f64,
        azimuth_deg: f64,
        altitude_deg: f64,
        z_factor: f64,
        max_turn_deg: f64,
        strength: f64,
    },
    /// Finite sampled solid-angle visible sky, analytically integrated vertically.
    HorizonSkyViewV1 {
        elevation: TerrainInput,
        radius_m: f64,
        preview: TerrainHorizonSamplingV1,
        final_sampling: TerrainHorizonSamplingV1,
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
    /// Endpoint-clamped input normalization, pow(x, 1/gamma), output remapping.
    LevelsV1 {
        shade: TerrainInput,
        input_range: [f64; 2],
        gamma: f64,
        output_range: [f64; 2],
    },
    ClampShadeV1 {
        shade: TerrainInput,
        range: [f64; 2],
    },
    /// Separable square Gaussian; complete support, physical ground metres.
    BlurShadeV1 {
        shade: TerrainInput,
        sigma_m: f64,
        truncate_sigma: f64,
    },
    /// clamp(shade + amount * (shade - Gaussian(shade)), 0, 1).
    UnsharpShadeV1 {
        shade: TerrainInput,
        sigma_m: f64,
        truncate_sigma: f64,
        amount: f64,
    },
    ElevationMaskV1 {
        elevation: TerrainInput,
        range_m: [f64; 2],
    },
    SlopeMaskV1 {
        slope: TerrainInput,
        range_deg: [f64; 2],
    },
    /// Slope validity separates undefined flat aspect from missing support.
    AspectMaskV1 {
        slope: TerrainInput,
        aspect: TerrainInput,
        range: TerrainAspectRange,
        flat: TerrainFlatAspect,
    },
    /// Explicit project polygon input. The SQL filter belongs to this mask,
    /// not to display style rules; hidden layers remain usable inputs.
    VectorMaskV1 {
        layer: crate::LayerId,
        filter: Option<String>,
    },
    InvertMaskV1 {
        mask: TerrainInput,
    },
    CombineMaskV1 {
        left: TerrainInput,
        right: TerrainInput,
        mode: TerrainMaskCombine,
    },
    /// Separable Gaussian at processing-cell centres; fixed 3-sigma support.
    /// Missing support stays invalid. Zero sigma is an exact bypass.
    FeatherMaskV1 {
        mask: TerrainInput,
        sigma_m: f64,
    },
    /// Non-destructive affine shade artwork on the exact fixed edit grid.
    RetouchShadeV1 {
        shade: TerrainInput,
        edits: super::TerrainRetouchId,
    },
    /// Independent valid coverage inside the edit grid, including DEM nodata.
    PaintedMaskV1 {
        edits: super::TerrainRetouchId,
    },
    /// Removes relief variation toward neutral white; never changes alpha/DEM.
    FlattenShadeV1 {
        shade: TerrainInput,
        mask: TerrainInput,
    },
    /// Premultiplied linear-light interpolation (or lower-stop step, including
    /// exact ties), endpoint clamping. Palette coordinate = elevation-reference_m.
    TintV1 {
        elevation: TerrainInput,
        stops: Vec<TerrainTintStop>,
        stepped: bool,
        reference_m: f64,
    },
    /// Darken premultiplied linear RGB by (1-strength)+strength*shade,
    /// preserving alpha bits. Missing shade preserves valid color; missing
    /// color remains invalid. Both inputs are scheduled, including strength=0.
    /// Filled provenance is color.filled OR (strength>0 && shade.valid && shade.filled).
    ModulateColorV1 {
        color: TerrainInput,
        shade: TerrainInput,
        strength: f64,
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

#[derive(Debug, Clone, PartialEq, Serialize, schemars::JsonSchema)]
pub struct TerrainDocument {
    #[schemars(range(min = 3, max = 3))]
    pub version: u32,
    /// Last valid source wins; ordering is durable, not completion order.
    pub sources: Vec<TerrainSource>,
    /// Missing only in an unresolved legacy import, never a runtime default.
    pub processing: Option<TerrainProcessing>,
    /// None after migration: preparation must explicitly choose a numeric policy.
    pub preprocessing: Option<super::TerrainPreprocessing>,
    pub map_scale_denominator: Option<f64>,
    pub pipeline: TerrainPipeline,
    /// Complete package inventory, including retained artwork.
    pub managed_files: Vec<ManagedTerrainFile>,
    /// Physical input inventory only. Derived elevation products must never
    /// depend on a creative stroke or its enabled state.
    pub source_managed_files: Vec<ManagedTerrainFile>,
    pub retouch: Vec<super::TerrainRetouchLayer>,
    pub legacy_notes: Vec<String>,
    /// Original v1 parameters, retained verbatim while processing is unresolved.
    pub legacy: Option<super::LegacyTerrainPipeline>,
}

impl<'de> Deserialize<'de> for TerrainDocument {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = serde_json::Value::deserialize(deserializer)?;
        let version = value
            .get("version")
            .and_then(serde_json::Value::as_u64)
            .ok_or_else(|| serde::de::Error::custom("terrain document version is required"))?;
        if !(1..=u64::from(TERRAIN_VERSION)).contains(&version) {
            return Err(serde::de::Error::custom(format!(
                "unsupported terrain format version {version}; supported versions are 1–{TERRAIN_VERSION}"
            )));
        }
        if version < 3
            && (value.get("source_managed_files").is_some() || value.get("retouch").is_some())
        {
            return Err(serde::de::Error::custom(
                "terrain versions 1–2 cannot contain version 3 retouch metadata",
            ));
        }
        if version == 1 {
            let supplied = value.get("preprocessing").is_some_and(|v| !v.is_null())
                || value
                    .get("sources")
                    .and_then(serde_json::Value::as_array)
                    .is_some_and(|sources| {
                        sources.iter().any(|s| {
                            s.get("preparation").is_some_and(|v| !v.is_null())
                                || s.pointer("/band/sample_type").is_some_and(|v| !v.is_null())
                                || s.pointer("/band/nodata/type")
                                    .and_then(serde_json::Value::as_str)
                                    .is_some_and(|kind| {
                                        matches!(kind, "int64" | "u_int64" | "uint64")
                                    })
                        })
                    });
            if supplied {
                return Err(serde::de::Error::custom(
                    "terrain version 1 cannot contain version 2 preparation metadata",
                ));
            }
        }
        #[derive(Deserialize)]
        struct Wire {
            sources: Vec<TerrainSource>,
            processing: Option<TerrainProcessing>,
            preprocessing: Option<super::TerrainPreprocessing>,
            map_scale_denominator: Option<f64>,
            pipeline: TerrainPipeline,
            managed_files: Vec<ManagedTerrainFile>,
            source_managed_files: Option<Vec<ManagedTerrainFile>>,
            #[serde(default)]
            retouch: Vec<super::TerrainRetouchLayer>,
            legacy_notes: Vec<String>,
            legacy: Option<super::LegacyTerrainPipeline>,
        }
        let wire: Wire = serde_json::from_value(value).map_err(serde::de::Error::custom)?;
        let source_managed_files = if version < 3 {
            wire.managed_files.clone()
        } else {
            wire.source_managed_files.ok_or_else(|| {
                serde::de::Error::custom("terrain version 3 requires source_managed_files")
            })?
        };
        Ok(Self {
            version: TERRAIN_VERSION,
            sources: wire.sources,
            processing: wire.processing,
            preprocessing: wire.preprocessing,
            map_scale_denominator: wire.map_scale_denominator,
            pipeline: wire.pipeline,
            managed_files: wire.managed_files,
            source_managed_files,
            retouch: wire.retouch,
            legacy_notes: wire.legacy_notes,
            legacy: wire.legacy,
        })
    }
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
    SlopeDegrees(Vec<f32>),
    AspectDegrees(Vec<f32>),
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
