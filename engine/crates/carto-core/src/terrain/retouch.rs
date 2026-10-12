//! Editable artwork on an explicitly frozen metric grid. Rasterized tiles are
//! caches; these immutable stroke records are the durable source of truth.
use super::{ManagedTerrainFile, ProcessingGrid};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub const RETOUCH_VERSION: u32 = 1;
pub const RETOUCH_SUBPIXELS: i64 = 1024;
/// Keeps lattice coordinates exact in f64 and orientation arithmetic in i128.
pub const RETOUCH_MAX_COORDINATE: i64 = 1 << 50;
pub const RETOUCH_MAX_STROKES: usize = 4096;
pub const RETOUCH_MAX_POINTS_PER_STROKE: usize = 8192;
pub const RETOUCH_MAX_POINTS: usize = 262_144;
pub const RETOUCH_MAX_BYTES: u64 = 16 << 20;
pub const RETOUCH_MAX_MANIFEST_BYTES: u64 = 4 << 20;
pub const RETOUCH_STROKE_HEADER_BYTES: u64 = 48;
pub const RETOUCH_ALGORITHM: &str = "georeferenced-retouch-strokes/1";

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
pub struct TerrainRetouchId(pub Uuid);
impl TerrainRetouchId {
    pub fn new() -> Self {
        Self(Uuid::new_v4())
    }
}
impl Default for TerrainRetouchId {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TerrainRetouchKind {
    Shade,
    Mask,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TerrainBrushMode {
    Lighten,
    Darken,
    EraseShade,
    PaintMask,
    EraseMask,
}
impl TerrainBrushMode {
    pub fn kind(self) -> TerrainRetouchKind {
        match self {
            Self::Lighten | Self::Darken | Self::EraseShade => TerrainRetouchKind::Shade,
            Self::PaintMask | Self::EraseMask => TerrainRetouchKind::Mask,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TerrainBrushV1 {
    pub radius_m: f64,
    pub hardness: f64,
    pub strength: f64,
}
impl TerrainBrushV1 {
    pub fn validate(self) -> Result<(), String> {
        if !self.radius_m.is_finite()
            || self.radius_m <= 0.
            || !self.hardness.is_finite()
            || !(0. ..=1.).contains(&self.hardness)
            || !self.strength.is_finite()
            || !(0. ..=1.).contains(&self.strength)
        {
            return Err(
                "brush needs a positive finite radius and hardness/strength in [0,1]".into(),
            );
        }
        Ok(())
    }
}

/// Absolute pixel-corner coordinates, quantized once to 1/1024 cell. Rows point
/// south. Signed addresses preserve strokes outside later source coverage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TerrainEditPoint {
    pub x: i64,
    pub y: i64,
}
impl TerrainEditPoint {
    pub fn from_pixel_corner(point: [f64; 2]) -> Result<Self, String> {
        let encode = |v: f64| -> Result<i64, String> {
            let q = (v * RETOUCH_SUBPIXELS as f64).round(); // Half ties away from zero.
            if !q.is_finite() || q.abs() > RETOUCH_MAX_COORDINATE as f64 {
                Err("retouch coordinate exceeds the exact fixed-grid address range".into())
            } else {
                Ok(q as i64)
            }
        };
        Ok(Self {
            x: encode(point[0])?,
            y: encode(point[1])?,
        })
    }
    pub fn validate(self) -> Result<(), String> {
        if self.x.unsigned_abs() > RETOUCH_MAX_COORDINATE as u64
            || self.y.unsigned_abs() > RETOUCH_MAX_COORDINATE as u64
        {
            return Err("retouch coordinate exceeds the exact fixed-grid address range".into());
        }
        Ok(())
    }
    pub fn pixel_corner(self) -> [f64; 2] {
        [
            self.x as f64 / RETOUCH_SUBPIXELS as f64,
            self.y as f64 / RETOUCH_SUBPIXELS as f64,
        ]
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TerrainStrokeV1 {
    pub version: u32,
    pub mode: TerrainBrushMode,
    pub brush: TerrainBrushV1,
    pub points: Vec<TerrainEditPoint>,
}
impl TerrainStrokeV1 {
    pub fn validate(&self) -> Result<(), String> {
        if self.version != RETOUCH_VERSION {
            return Err("unsupported retouch stroke version".into());
        }
        self.brush.validate()?;
        if self.points.is_empty() || self.points.len() > RETOUCH_MAX_POINTS_PER_STROKE {
            return Err("a stroke must contain 1–8192 bounded points".into());
        }
        for point in &self.points {
            point.validate()?;
        }
        Ok(())
    }
}

/// Conservative half-open edit-cell rectangle. Verified against decoded
/// geometry before it may be used to skip any stroke during tile evaluation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TerrainStrokeBounds {
    pub min: [i64; 2],
    pub max: [i64; 2],
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TerrainStrokeReference {
    pub file: ManagedTerrainFile,
    pub points: u32,
    pub bounds: TerrainStrokeBounds,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TerrainRetouchManifest {
    pub version: u32,
    pub grid: ProcessingGrid,
    pub kind: TerrainRetouchKind,
    pub strokes: Vec<TerrainStrokeReference>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TerrainRetouchLayer {
    pub id: TerrainRetouchId,
    pub kind: TerrainRetouchKind,
    pub grid: ProcessingGrid,
    pub enabled: bool,
    /// None is exact empty artwork. Reset changes references, never source DEMs.
    pub manifest: Option<ManagedTerrainFile>,
    /// Manifest and ordered stroke chunks; explicit inventory supports bounded
    /// save/history leases without opening any file under the session lock.
    pub resources: Vec<ManagedTerrainFile>,
}
impl TerrainRetouchLayer {
    /// Source revisions may change independently of artwork. Only the exact
    /// declared lattice is automatically reusable; #318 owns explicit review
    /// of other replacements and must never relabel these stored coordinates.
    pub fn grid_compatibility(&self, proposed: &ProcessingGrid) -> TerrainRetouchCompatibility {
        if &self.grid == proposed {
            TerrainRetouchCompatibility::CompatibleSameGrid
        } else {
            TerrainRetouchCompatibility::GridChanged {
                edits: self.id,
                original: self.grid.clone(),
                proposed: proposed.clone(),
            }
        }
    }
    pub fn validate(&self) -> Result<(), String> {
        self.grid.validate().map_err(|e| e.to_string())?;
        if self.resources.len() > RETOUCH_MAX_STROKES + 1 {
            return Err("retouch resource inventory exceeds 4097 files".into());
        }
        if self.manifest.is_none() != self.resources.is_empty()
            || self
                .manifest
                .as_ref()
                .is_some_and(|f| !self.resources.contains(f))
        {
            return Err("retouch manifest and resource inventory disagree".into());
        }
        if self
            .manifest
            .as_ref()
            .is_some_and(|f| f.bytes > RETOUCH_MAX_MANIFEST_BYTES)
        {
            return Err("retouch manifest exceeds 4 MiB".into());
        }
        let mut paths = std::collections::BTreeSet::new();
        let mut bytes = 0u64;
        for file in &self.resources {
            if file.path.len() > 1024 {
                return Err("retouch resource path exceeds 1024 bytes".into());
            }
            file.validate().map_err(|e| e.to_string())?;
            if Some(file) != self.manifest.as_ref()
                && !(RETOUCH_STROKE_HEADER_BYTES
                    ..=RETOUCH_STROKE_HEADER_BYTES + 16 * RETOUCH_MAX_POINTS_PER_STROKE as u64)
                    .contains(&file.bytes)
            {
                return Err("retouch chunk length exceeds the versioned stroke format".into());
            }
            if !paths.insert(file.path.to_ascii_lowercase()) {
                return Err("duplicate retouch resource path".into());
            }
            bytes = bytes
                .checked_add(file.bytes)
                .ok_or("retouch byte count overflow")?;
        }
        if bytes > RETOUCH_MAX_BYTES {
            return Err("retouch artwork exceeds 16 MiB".into());
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum TerrainRetouchCompatibility {
    CompatibleSameGrid,
    OutsideCoverage {
        edits: TerrainRetouchId,
        bounds: TerrainStrokeBounds,
    },
    GridChanged {
        edits: TerrainRetouchId,
        original: ProcessingGrid,
        proposed: ProcessingGrid,
    },
    MissingOrCorruptEditAsset {
        edits: TerrainRetouchId,
        diagnostic: String,
    },
}
