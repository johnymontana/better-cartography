//! Wire types for the draft format. Unknown additive fields are ignored.
//! The original manifest bytes, including unknown fields, are always hashed.
use super::lattice::FrameGeoref;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Clone, Copy, Debug, Serialize, Deserialize, JsonSchema)]
pub struct Format {
    pub major: u32,
    pub minor: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct IntegrityTable {
    pub name: String,
    pub key: Vec<String>,
    pub columns: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Integrity {
    pub algorithm: String,
    pub tables: Vec<IntegrityTable>,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct Manifest {
    pub format: Format,
    pub requires: Vec<String>,
    pub optional: Vec<String>,
    pub map: Identity,
    pub writer: WriterInfo,
    pub color: Color,
    pub tile_px: u32,
    #[schemars(length(max = 16))]
    pub groups: Vec<ToggleGroup>,
    pub label_policy: LabelPolicy,
    #[schemars(length(min = 1, max = 64))]
    pub sheets: Vec<Sheet>,
    pub legend: Vec<LegendEntry>,
    pub credits: Credits,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub return_hint: String,
    pub onward_sharing: Sharing,
    pub findings: Vec<Finding>,
    pub integrity: Integrity,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct Identity {
    pub map_id: Uuid,
    pub document_id: Uuid,
    pub profile_id: Uuid,
    pub build_id: Uuid,
    pub sequence: u64,
    pub fingerprint: String,
    pub title: String,
    pub published_at: String,
    pub content_language: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct WriterInfo {
    pub engine: String,
    pub proj: String,
    pub min_reader: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct Color {
    pub space: String,
    pub bits: u8,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct ToggleGroup {
    pub id: String,
    pub name: String,
    pub default_on: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct Sheet {
    pub id: u32,
    pub kind: SheetKind,
    pub name: String,
    pub unit: String,
    pub size: [f64; 2],
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reference_scale: Option<f64>,
    pub background: String,
    pub level_choice: LevelChoice,
    pub max_upsample: f64,
    #[schemars(length(min = 1, max = 24))]
    pub levels: Vec<Level>,
    #[schemars(length(min = 1, max = 16))]
    pub planes: Vec<Plane>,
    pub compose: Vec<ComposeStep>,
    pub frames: Vec<Frame>,
    pub pick: Vec<PickLayer>,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct Level {
    pub level: u32,
    pub kind: LevelKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub design_scale: Option<f64>,
    pub px_per_unit: f64,
    pub size_px: [u32; 2],
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct Plane {
    pub plane: u32,
    pub role: PlaneRole,
    pub alpha: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum ComposeStep {
    Plane {
        plane: u32,
        #[serde(rename = "if", skip_serializing_if = "Option::is_none")]
        group: Option<String>,
    },
    Frame {
        frame: String,
        mask: u32,
        steps: Vec<ComposeStep>,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct Frame {
    pub id: String,
    pub name: String,
    pub z: i32,
    pub outline: Vec<[f64; 2]>,
    pub georef: FrameGeoref,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub opens_sheet: Option<u32>,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct PickLayer {
    pub pick: u32,
    pub frame: String,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    pub grid_divisor: u32,
    pub title_field: String,
    pub fields: Vec<Field>,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct Field {
    pub key: String,
    pub label: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct LegendEntry {
    pub sheet: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    pub label: String,
    pub swatch: String,
    pub min_scale: Option<f64>,
    pub max_scale: Option<f64>,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct Credits {
    pub on_map: Vec<String>,
    pub full: Vec<SourceCredit>,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct SourceCredit {
    pub title: String,
    pub credit: String,
    pub licence: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct Finding {
    pub kind: FindingKind,
    pub code: String,
    pub subject: String,
    pub message: String,
}

macro_rules! wire_enum {
    ($name:ident { $($variant:ident),+ }) => {
        #[derive(Clone, Copy, Debug, Serialize, Deserialize, JsonSchema, Eq, PartialEq)]
        #[serde(rename_all = "snake_case")]
        pub enum $name { $($variant),+ }
    };
}
wire_enum!(SheetKind { View, Page });
wire_enum!(LevelKind { Built, Overview });
wire_enum!(LevelChoice {
    Density,
    DesignFloor
});
wire_enum!(PlaneRole {
    Base,
    Group,
    AlwaysOn,
    Mask
});
wire_enum!(LabelPolicy { PlacedAllOn });
wire_enum!(FindingKind {
    Retained,
    Transformed,
    Omitted,
    Blocked
});
wire_enum!(Sharing {
    Allowed,
    AskAuthor,
    NotAllowed
});
