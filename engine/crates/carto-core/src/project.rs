use std::collections::BTreeMap;
use std::fmt;
use std::path::PathBuf;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use uuid::Uuid;

use crate::art::text_style::{TextStyle, validate_text_style_links, validate_text_styles};
use crate::art::{Page, validate_pages};
use crate::color::{Swatch, validate_links, validate_swatches};
use crate::color_profile::DocumentColor;
use crate::display_list::BlendMode;
use crate::feature_override::FeatureOverrides;
use crate::geo::{Bbox, Crs};
use crate::published::profile::{PublishProfile, validate_profiles};
use crate::style::{RasterStyle, VectorStyle};
use crate::terrain::{LegacyTerrainPipeline, TerrainDiagnostic, TerrainDocument, TerrainPreset};
use crate::visibility::VisibilitySettings;

/// Minimum readers for pages, visibility settings, terrain lineage, layer and artwork effects, and editable geometry.
pub const BASE_SCHEMA_VERSION: u32 = 6;
const VISIBILITY_SCHEMA_VERSION: u32 = 7;
const TERRAIN_SURFACE_SCHEMA_VERSION: u32 = 8;
const MEASUREMENT_SCHEMA_VERSION: u32 = 9;
/// Minimum reader for an external artwork link.
pub(crate) const LINKED_IMAGE_SCHEMA_VERSION: u32 = 10;
pub(crate) const LAYER_EFFECT_SCHEMA_VERSION: u32 = 11;
const REPRESENTATION_SCHEMA_VERSION: u32 = 12;
pub(crate) const ART_PAINT_SCHEMA_VERSION: u32 = 13;
pub(crate) const STROKE_SCHEMA_VERSION: u32 = 15;
const PRINT_PRESET_SCHEMA_VERSION: u32 = 16;
pub(crate) const FREEZE_SCHEMA_VERSION: u32 = 17;
pub(crate) const LIBRARY_SCHEMA_VERSION: u32 = 18;
pub(crate) const STOP_LINK_SCHEMA_VERSION: u32 = 19;
pub(crate) const SHAPE_SCHEMA_VERSION: u32 = 20;
pub(crate) const INDICATOR_SCHEMA_VERSION: u32 = 21;
pub(crate) const DERIVED_SCHEMA_VERSION: u32 = 22;
pub(crate) const THEMATIC_SCHEMA_VERSION: u32 = 23;
pub(crate) const LABEL_STYLE_SCHEMA_VERSION: u32 = 24;
pub(crate) const LOCAL_SCHEMA_VERSION: u32 = 25;
const RASTER_PREPARATION_SCHEMA_VERSION: u32 = 26;
pub(crate) const EDITABLE_SCHEMA_VERSION: u32 = 27;
const RASTER_SAMPLE_SCHEMA_VERSION: u32 = 28;
pub(crate) const COVERAGE_SCHEMA_VERSION: u32 = 29;
pub(crate) const PROFILE_SCHEMA_VERSION: u32 = 30;
const CATALOG_SCHEMA_VERSION: u32 = 31;
const SCENE_SCHEMA_VERSION: u32 = 32;
const SCENE_VIEW_SCHEMA_VERSION: u32 = 33;
const SCENE_APPEARANCE_SCHEMA_VERSION: u32 = 34;
const SCENE_FEATURE_SCHEMA_VERSION: u32 = 35;
const SCENE_PROFILE_SCHEMA_VERSION: u32 = 36;
pub(crate) const TERRAIN_FRAME_SCHEMA_VERSION: u32 = 37;
pub(crate) const TERRAIN_LABEL_SCHEMA_VERSION: u32 = 38;
pub(crate) const TERRAIN_REQUIREMENTS_SCHEMA_VERSION: u32 = 39;
const PUBLISH_PROFILE_SCHEMA_VERSION: u32 = 40;
pub const SCHEMA_VERSION: u32 = PUBLISH_PROFILE_SCHEMA_VERSION;
pub(crate) const SUPPORTED_SCHEMA_VERSIONS: &str = "1–13 and 15–40";

pub fn supported_schema_version(version: u64) -> bool {
    (1..=u64::from(ART_PAINT_SCHEMA_VERSION)).contains(&version)
        || version == u64::from(STROKE_SCHEMA_VERSION)
        || version == u64::from(PRINT_PRESET_SCHEMA_VERSION)
        || version == u64::from(FREEZE_SCHEMA_VERSION)
        || version == u64::from(LIBRARY_SCHEMA_VERSION)
        || version == u64::from(STOP_LINK_SCHEMA_VERSION)
        || version == u64::from(DERIVED_SCHEMA_VERSION)
        || version == u64::from(LABEL_STYLE_SCHEMA_VERSION)
        || version == u64::from(EDITABLE_SCHEMA_VERSION)
        || version == u64::from(COVERAGE_SCHEMA_VERSION)
        || version == u64::from(LOCAL_SCHEMA_VERSION)
        || version == u64::from(INDICATOR_SCHEMA_VERSION)
        || version == u64::from(SHAPE_SCHEMA_VERSION)
        || version == u64::from(THEMATIC_SCHEMA_VERSION)
        || version == u64::from(RASTER_PREPARATION_SCHEMA_VERSION)
        || version == u64::from(RASTER_SAMPLE_SCHEMA_VERSION)
        || version == u64::from(PROFILE_SCHEMA_VERSION)
        || version == u64::from(CATALOG_SCHEMA_VERSION)
        || version == u64::from(SCENE_SCHEMA_VERSION)
        || version == u64::from(SCENE_VIEW_SCHEMA_VERSION)
        || version == u64::from(SCENE_APPEARANCE_SCHEMA_VERSION)
        || version == u64::from(SCENE_FEATURE_SCHEMA_VERSION)
        || version == u64::from(SCENE_PROFILE_SCHEMA_VERSION)
        || version == u64::from(TERRAIN_FRAME_SCHEMA_VERSION)
        || version == u64::from(TERRAIN_LABEL_SCHEMA_VERSION)
        || version == u64::from(TERRAIN_REQUIREMENTS_SCHEMA_VERSION)
        || version == u64::from(PUBLISH_PROFILE_SCHEMA_VERSION)
}

/// The deepest JSON nesting [`Project::from_json`] reads: room for the
/// deepest artwork groups (`art::MAX_GROUP_DEPTH`, three levels each) with
/// what surrounds and fills them, and a bound on the parser's recursion.
pub const MAX_PROJECT_JSON_DEPTH: usize = 320;

/// How deep `json`'s arrays and objects nest, brackets inside strings not
/// counted. Malformed text is the parser's to refuse.
pub(crate) fn json_depth(json: &str) -> usize {
    let (mut depth, mut deepest) = (0usize, 0usize);
    let (mut in_string, mut escaped) = (false, false);
    for byte in json.bytes() {
        if in_string {
            match byte {
                _ if escaped => escaped = false,
                b'\\' => escaped = true,
                b'"' => in_string = false,
                _ => {}
            }
            continue;
        }
        match byte {
            b'"' => in_string = true,
            b'[' | b'{' => {
                depth += 1;
                deepest = deepest.max(depth);
            }
            b']' | b'}' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    deepest
}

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
pub struct LayerId(pub Uuid);

impl LayerId {
    pub fn new() -> Self {
        LayerId(Uuid::new_v4())
    }
}

impl Default for LayerId {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Display for LayerId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl FromStr for LayerId {
    type Err = uuid::Error;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Uuid::parse_str(s).map(LayerId)
    }
}

/// A document's stable identity. Assigned when a project is created (or
/// when a package from before schema 5 is first opened) and kept across
/// saves; Save As forks it, recording the old id as the parent, so
/// conversation history keyed by it is never silently shared (#496, #324).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(transparent)]
pub struct DocumentId(pub Uuid);

impl DocumentId {
    pub fn new() -> Self {
        DocumentId(Uuid::new_v4())
    }
}

impl Default for DocumentId {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Display for DocumentId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl FromStr for DocumentId {
    type Err = uuid::Error;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Uuid::parse_str(s).map(DocumentId)
    }
}

/// A recursive reader gate applies to both group trees, including disabled effects.
fn project_reader_schema(schema: &mut schemars::Schema) {
    use serde_json::{Value, json};
    // Requiring the property also matters for empty layers and absent pages.
    let field = |name: &str, condition: Value| json!({"type": "object", "required": [name], "properties": {(name): condition}});
    let contains =
        |name: &str, item: Value| field(name, json!({"type": "array", "contains": item}));
    let layer = json!({"$anchor": "effectLayer", "anyOf": [
        field("effects", json!({"type": "array", "minItems": 1})),
        contains("children", json!({"$ref": "#effectLayer"}))
    ]});
    let edge_type = field(
        "type",
        json!({"enum": ["inner_shadow", "inner_glow", "outer_glow"]}),
    );
    let artwork = json!({"$anchor": "edgeArtwork", "anyOf": [
        field("appearance", contains("effects", field("kind", edge_type))),
        field("kind", contains("children", json!({"$ref": "#edgeArtwork"})))
    ]});
    let edges = json!({"$anchor": "edgeEffects", "anyOf": [
        contains("layers", layer),
        contains("pages", contains("items", artwork))
    ]});
    let surface_layer = json!({"$anchor": "surfaceLayer", "anyOf": [
        field("provenance", json!({"type": "object", "required": ["kind"], "properties": {"kind": {"const": "terrain_surface_v1"}}})),
        contains("children", json!({"$ref": "#surfaceLayer"}))
    ]});
    // A geometry override can be active for a layer/frame, or held after a refresh.
    let geometry_override = field("geometry", json!({"type": "object"}));
    let representation_map = json!({"$anchor": "representationMap",
        "not": {"additionalProperties": {"not": geometry_override}}});
    let representation_layer = json!({"$anchor":"representationLayer","anyOf":[
        contains("children", json!({"$ref":"#representationLayer"})),
        field("feature_overrides",json!({"anyOf":[
            field("layer", representation_map),
            field("frames", json!({"not":{"additionalProperties":{"not":{"$ref":"#representationMap"}}}})),
            contains("conflicts", field("override", geometry_override))
        ]}))
    ]});
    let representation = contains("layers", representation_layer);
    let has_representation = contains("layers", json!({"$ref":"#representationLayer"}));
    let detail = json!({"allOf":[field("type",json!({"const":"stroke"})), {"anyOf":[
        field("align",json!({"enum":["inside","outside"]})),
        field("width_profile",json!({"type":"array","minItems":1})),
        field("markers",json!({"anyOf":[field("start", json!({"type":"object"})),field("end", json!({"type":"object"}))]}))
    ]}]});
    let detailed_node = json!({"$anchor":"strokeDetailNode","anyOf":[
        field("appearance",contains("slots",field("kind",detail))),
        field("kind",contains("children",json!({"$ref":"#strokeDetailNode"})))
    ]});
    let detailed = contains("pages", contains("items", detailed_node));
    let paint = field("type", json!({"enum":["gradient","pattern"]}));
    let appearance = json!({"anyOf":[field("fill", paint.clone()), field("stroke", field("paint", paint.clone())), contains("slots", field("paint", paint))]});
    let node = json!({"$anchor":"paintedArt","anyOf":[field("appearance", appearance), field("kind", contains("children", json!({"$ref":"#paintedArt"})))]});
    let art = contains("pages", contains("items", node));
    let has_detail = json!({"$ref":"#detailedStrokes"});
    let has_art = json!({"anyOf":[{"$ref":"#complexArtwork"}, has_detail]});
    let after_effects = json!({"anyOf":[has_art,has_representation]});
    let modern = json!({"anyOf":[{"$ref":"#edgeEffects"},after_effects]});
    let linked_node = json!({"$anchor":"linkedImageNode","anyOf":[
        field("kind",json!({"allOf":[field("type",json!({"const":"image"})),field("link",json!({"type":"object"}))]})),
        field("kind",contains("children",json!({"$ref":"#linkedImageNode"})))
    ]});
    let linked = contains("pages", contains("items", linked_node));
    let links_or_newer = json!({"anyOf":[{"$ref":"#linkedArtwork"}, modern]});
    let surface = contains("layers", surface_layer);
    let higher_than_visibility = json!({"anyOf": [
        contains("layers", json!({"$ref": "#surfaceLayer"})), links_or_newer
    ]});
    let mut readers = json!([
        {"properties": {"schema_version": {"const": 6}, "measurement_policy": false},
         "not": {"anyOf": [{"required": ["visibility"]}, higher_than_visibility]}},
        {"properties": {"schema_version": {"const": 7}, "measurement_policy": false, "visibility": {"type": "object"}},
         "required": ["visibility"], "not": higher_than_visibility},
        {"properties": {"schema_version": {"const": 8}, "measurement_policy": false, "visibility": {"type": "object"}},
         "allOf": [surface], "not": links_or_newer},
        {"properties": {"schema_version": {"const": 9}, "measurement_policy": {"type": "object"}, "visibility": {"type": "object"}},
         "required": ["measurement_policy"], "not": links_or_newer},
        {"properties": {"schema_version": {"const": 10}, "measurement_policy": {"type": "object"}, "visibility": {"type": "object"}},
         "allOf": [{"$anchor":"linkedArtwork","allOf":[linked]}], "not": modern},
        {"properties": {"schema_version": {"const": 11}, "measurement_policy": {"type": "object"}, "visibility": {"type": "object"}},
         "allOf": [edges], "not": after_effects},
        {"properties": {"schema_version": {"const": 12}, "measurement_policy": {"type": "object"}, "visibility": {"type": "object"}},
         "allOf": [representation], "not": has_art},
        {"properties": {"schema_version": {"const": 13}, "measurement_policy": {"type": "object"}, "visibility": {"type": "object"}},
         "allOf": [{"$anchor":"complexArtwork","allOf":[art]}], "not": has_detail},
        {"properties": {"schema_version": {"const": 15}, "measurement_policy": {"type": "object"}, "visibility": {"type": "object"}},
         "allOf": [{"$anchor":"detailedStrokes","allOf":[detailed]}]}
    ]);
    let variants = readers
        .as_array_mut()
        .expect("reader alternatives are an array");
    for variant in &mut *variants {
        variant["properties"]["export_presets"] = json!(false);
    }
    variants.push(json!({
        "properties": {
            "schema_version": {"const": PRINT_PRESET_SCHEMA_VERSION},
            "export_presets": {"type": "object", "minProperties": 1, "maxProperties": 128}
        },
        "required": ["export_presets"]
    }));
    let frozen = json!({"$anchor":"frozenNode","anyOf":[
        field("provenance",json!({"type":"object"})),
        field("kind",contains("children",json!({"$ref":"#frozenNode"})))
    ]});
    let reusable = json!({"$anchor":"libraryNode","anyOf":[
        field("graphic_style", json!({"type":"string"})),
        field("kind",field("type",json!({"const":"symbol_instance"}))),
        field("kind",contains("children",json!({"$ref":"#libraryNode"})))
    ]});
    let library = json!({"anyOf":[
        field("symbols",json!({"type":"array","minItems":1})),
        field("graphic_styles",json!({"type":"array","minItems":1})),
        contains("pages",contains("items",reusable))
    ]});
    let appearance = field(
        "appearance",
        contains(
            "slots",
            field(
                "paint",
                contains("stops", field("swatch", json!({"type":"string"}))),
            ),
        ),
    );
    let linked = json!({"$anchor":"stopNode","anyOf":[
        appearance,field("kind",contains("children",json!({"$ref":"#stopNode"})))
    ]});
    schema.insert(
        "if".into(),
        json!({"anyOf":[
            contains("pages",contains("items",linked)),
            contains("symbols",contains("items",json!({"$ref":"#stopNode"}))),
            contains("graphic_styles", appearance)
        ]}),
    );
    schema.insert(
        "then".into(),
        field("schema_version", json!({"const":STOP_LINK_SCHEMA_VERSION})),
    );
    schema.insert(
        "else".into(),
        json!({
            "if":library, "then":field("schema_version",json!({"const":LIBRARY_SCHEMA_VERSION})),
            "else":{
            "if": contains("pages", contains("items", frozen)),
            "then": field("schema_version", json!({"const":FREEZE_SCHEMA_VERSION})),
            "else": field("schema_version", json!({"maximum":PRINT_PRESET_SCHEMA_VERSION}))},
        }),
    );
    variants.push(json!({
        "properties":{"schema_version":{"const":FREEZE_SCHEMA_VERSION}}
    }));
    variants.push(json!({"properties":{"schema_version":{"const":LIBRARY_SCHEMA_VERSION}}}));
    variants.push(json!({"properties":{"schema_version":{"const":STOP_LINK_SCHEMA_VERSION}}}));
    variants.push(json!({"properties":{"schema_version":{"const":SHAPE_SCHEMA_VERSION}}}));
    // Shape nodes can occur inside a group or inside a symbol definition.
    let shape = json!({"$anchor":"shapeNode","anyOf":[
        field("kind",field("type",json!({"enum":["ellipse","polygon","star","line"]}))),
        field("kind",contains("children",json!({"$ref":"#shapeNode"})))
    ]});
    let previous = json!({
        "if": schema.remove("if").unwrap(),
        "then": schema.remove("then").unwrap(),
        "else": schema.remove("else").unwrap(),
    });
    schema.insert(
        "if".into(),
        json!({"anyOf":[
            contains("pages",contains("items",shape)),
            contains("symbols",contains("items",json!({"$ref":"#shapeNode"})))
        ]}),
    );
    schema.insert(
        "then".into(),
        field("schema_version", json!({"const":SHAPE_SCHEMA_VERSION})),
    );
    schema.insert("else".into(), previous);
    let indicator = json!({"$anchor":"indicatorNode","anyOf":[
        field("kind",field("view",field("extent_indicators",json!({"type":"array","minItems":1})))),
        field("kind",contains("children",json!({"$ref":"#indicatorNode"})))
    ]});
    let older = json!({"if":schema.get("if"),"then":schema.get("then"),"else":schema.get("else")});
    schema.insert("if".into(), contains("pages", contains("items", indicator)));
    schema.insert(
        "then".into(),
        field("schema_version", json!({"const":INDICATOR_SCHEMA_VERSION})),
    );
    schema.insert("else".into(), older);
    variants.push(json!({"properties":{"schema_version":{"const":INDICATOR_SCHEMA_VERSION}}}));
    let derived = json!({"$anchor":"derivedLayer","anyOf":[
        field("derived_result",json!({"type":"object"})),
        contains("children",json!({"$ref":"#derivedLayer"}))
    ]});
    let older = json!({"if":schema.get("if"),"then":schema.get("then"),"else":schema.get("else")});
    schema.insert("if".into(), contains("layers", derived));
    schema.insert(
        "then".into(),
        field("schema_version", json!({"const":DERIVED_SCHEMA_VERSION})),
    );
    schema.insert("else".into(), older);
    variants.push(json!({"properties":{"schema_version":{"const":DERIVED_SCHEMA_VERSION}}}));
    let thematic = json!({"$anchor":"thematicLayer","anyOf":[
        field("thematic", json!({"type":"object"})),
        contains("children",json!({"$ref":"#thematicLayer"}))
    ]});
    let older = json!({"if":schema.get("if"),"then":schema.get("then"),"else":schema.get("else")});
    schema.insert("if".into(), contains("layers", thematic));
    schema.insert(
        "then".into(),
        field("schema_version", json!({"const":THEMATIC_SCHEMA_VERSION})),
    );
    schema.insert("else".into(), older);
    variants.push(json!({"properties":{"schema_version":{"const":THEMATIC_SCHEMA_VERSION}}}));
    let label = json!({"allOf":[field("type",json!({"const":"label"})),{"anyOf":[
        field("shield",json!({"type":"string"})),
        field("suppress_duplicates",json!({"const":true}))
    ]}]});
    let labelled = json!({"$anchor":"labelledLayer","anyOf":[
        field("style",contains("rules",field("symbol",contains("layers",label)))),
        contains("children",json!({"$ref":"#labelledLayer"}))
    ]});
    let older = json!({"if":schema.get("if"),"then":schema.get("then"),"else":schema.get("else")});
    schema.insert("if".into(), contains("layers", labelled));
    schema.insert(
        "then".into(),
        field(
            "schema_version",
            json!({"const":LABEL_STYLE_SCHEMA_VERSION}),
        ),
    );
    schema.insert("else".into(), older);
    variants.push(json!({"properties":{"schema_version":{"const":LABEL_STYLE_SCHEMA_VERSION}}}));
    let local = json!({"$anchor":"localFileLayer","anyOf":[
        field("provenance",field("kind",json!({"const":"local_file_v1"}))),
        contains("children",json!({"$ref":"#localFileLayer"}))
    ]});
    let older = json!({"if":schema.get("if"),"then":schema.get("then"),"else":schema.get("else")});
    schema.insert("if".into(), contains("layers", local));
    schema.insert(
        "then".into(),
        field("schema_version", json!({"const":LOCAL_SCHEMA_VERSION})),
    );
    schema.insert("else".into(), older);
    variants.push(json!({"properties":{"schema_version":{"const":LOCAL_SCHEMA_VERSION}}}));
    let prepared = json!({"$anchor":"preparedRaster","anyOf":[
        field("provenance",field("kind",json!({"const":"raster_preparation_v1"}))),
        contains("children",json!({"$ref":"#preparedRaster"}))
    ]});
    let older = json!({"if":schema.get("if"),"then":schema.get("then"),"else":schema.get("else")});
    schema.insert("if".into(), contains("layers", prepared));
    schema.insert(
        "then".into(),
        field(
            "schema_version",
            json!({"const":RASTER_PREPARATION_SCHEMA_VERSION}),
        ),
    );
    schema.insert("else".into(), older);
    variants
        .push(json!({"properties":{"schema_version":{"const":RASTER_PREPARATION_SCHEMA_VERSION}}}));
    let editable = json!({"$anchor":"editableLayer","anyOf":[
        field("derived_result",field("recipe",field("operation",json!({"const":"editable_v1"})))),
        contains("children",json!({"$ref":"#editableLayer"}))
    ]});
    let older = json!({"if":schema.get("if"),"then":schema.get("then"),"else":schema.get("else")});
    schema.insert("if".into(), contains("layers", editable));
    schema.insert(
        "then".into(),
        field("schema_version", json!({"const":EDITABLE_SCHEMA_VERSION})),
    );
    schema.insert("else".into(), older);
    variants.push(json!({"properties":{"schema_version":{"const":EDITABLE_SCHEMA_VERSION}}}));
    let sampled = json!({"$anchor":"sampledPoints","anyOf":[
        field("derived_result",field("recipe",field("operation",json!({"const":"raster_sample_v1"})))),
        contains("children",json!({"$ref":"#sampledPoints"}))
    ]});
    let older = json!({"if":schema.get("if"),"then":schema.get("then"),"else":schema.get("else")});
    schema.insert("if".into(), contains("layers", sampled));
    schema.insert(
        "then".into(),
        field(
            "schema_version",
            json!({"const":RASTER_SAMPLE_SCHEMA_VERSION}),
        ),
    );
    schema.insert("else".into(), older);
    variants.push(json!({"properties":{"schema_version":{"const":RASTER_SAMPLE_SCHEMA_VERSION}}}));
    let coverage = json!({"$anchor":"coverageLayer","anyOf":[
        field("coverage",json!({"type":"array","minItems":1})),
        contains("children",json!({"$ref":"#coverageLayer"}))
    ]});
    let older = json!({"if":schema.get("if"),"then":schema.get("then"),"else":schema.get("else")});
    schema.insert("if".into(), contains("layers", coverage));
    schema.insert(
        "then".into(),
        field("schema_version", json!({"const":COVERAGE_SCHEMA_VERSION})),
    );
    schema.insert("else".into(), older);
    variants.push(json!({"properties":{"schema_version":{"const":COVERAGE_SCHEMA_VERSION}}}));
    let profile = json!({"$anchor":"routeProfileNode","anyOf":[
        field("route_profile",json!({"type":"object"})),
        field("kind",contains("children",json!({"$ref":"#routeProfileNode"})))
    ]});
    let older = json!({"if":schema.get("if"),"then":schema.get("then"),"else":schema.get("else")});
    schema.insert(
        "if".into(),
        json!({"anyOf":[
            contains("pages",contains("items",profile)),
            contains("symbols",contains("items",json!({"$ref":"#routeProfileNode"})))
        ]}),
    );
    schema.insert(
        "then".into(),
        field("schema_version", json!({"const":PROFILE_SCHEMA_VERSION})),
    );
    schema.insert("else".into(), older);
    variants.push(json!({"properties":{"schema_version":{"const":PROFILE_SCHEMA_VERSION}}}));
    let older = json!({"if":schema.get("if"),"then":schema.get("then"),"else":schema.get("else")});
    schema.insert(
        "if".into(),
        field("catalog_sources", json!({"type":"array","minItems":1})),
    );
    schema.insert(
        "then".into(),
        field("schema_version", json!({"const":CATALOG_SCHEMA_VERSION})),
    );
    schema.insert("else".into(), older);
    variants.push(json!({"properties":{"schema_version":{"const":CATALOG_SCHEMA_VERSION}}}));
    let older = json!({"if":schema.get("if"),"then":schema.get("then"),"else":schema.get("else")});
    schema.insert("if".into(), json!({"required":["scenes"]}));
    schema.insert(
        "then".into(),
        json!({
            "if":field("scenes",json!({"contains":{"required":["profiles"]}})),
            "then":field("schema_version",json!({"const":SCENE_PROFILE_SCHEMA_VERSION})),
            "else":{
            "if":field("scenes",json!({"contains":{"required":["features"]}})),
            "then":field("schema_version",json!({"const":SCENE_FEATURE_SCHEMA_VERSION})),
            "else":{
            "if":field("scenes",json!({"contains":{"required":["appearance"]}})),
            "then":field("schema_version",json!({"const":SCENE_APPEARANCE_SCHEMA_VERSION})),
            "else":{
            "if":field("scenes",json!({"contains":{"required":["views"]}})),
            "then":field("schema_version", json!({"const":SCENE_VIEW_SCHEMA_VERSION})),
            "else":field("schema_version", json!({"const":SCENE_SCHEMA_VERSION})),
            },
            },
            },
        }),
    );
    schema.insert("else".into(), older);
    variants.push(json!({"properties":{"schema_version":{"const":SCENE_SCHEMA_VERSION}},"required":["scenes"]}));
    variants.push(json!({"properties":{"schema_version":{"const":SCENE_VIEW_SCHEMA_VERSION}},"required":["scenes"]}));
    variants.push(json!({"properties":{"schema_version":{"const":SCENE_APPEARANCE_SCHEMA_VERSION}},"required":["scenes"]}));
    variants.push(json!({"properties":{"schema_version":{"const":SCENE_FEATURE_SCHEMA_VERSION}},"required":["scenes"]}));
    variants.push(json!({"properties":{"schema_version":{"const":SCENE_PROFILE_SCHEMA_VERSION}},"required":["scenes"]}));
    let older = json!({"if":schema.get("if"),"then":schema.get("then"),"else":schema.get("else")});
    let frame = json!({"$anchor":"terrainFrameNode","anyOf":[
        field("kind",field("type",json!({"const":"terrain_frame"}))),
        field("kind",contains("children",json!({"$ref":"#terrainFrameNode"})))
    ]});
    schema.insert("if".into(), contains("pages", contains("items", frame)));
    schema.insert(
        "then".into(),
        field(
            "schema_version",
            json!({"const":TERRAIN_FRAME_SCHEMA_VERSION}),
        ),
    );
    schema.insert("else".into(), older);
    variants.push(json!({"properties":{"schema_version":{"const":TERRAIN_FRAME_SCHEMA_VERSION}},"required":["pages"]}));
    let older = json!({"if":schema.get("if"),"then":schema.get("then"),"else":schema.get("else")});
    let labelled = json!({"$anchor":"terrainLetteringNode","anyOf":[
        field("kind",field("labels",json!({"type":"array","minItems":1}))),
        field("kind",contains("children",json!({"$ref":"#terrainLetteringNode"})))
    ]});
    schema.insert("if".into(), contains("pages", contains("items", labelled)));
    schema.insert(
        "then".into(),
        field(
            "schema_version",
            json!({"const":TERRAIN_LABEL_SCHEMA_VERSION}),
        ),
    );
    schema.insert("else".into(), older);
    variants.push(json!({"properties":{"schema_version":{"const":TERRAIN_LABEL_SCHEMA_VERSION}},"required":["pages"]}));
    let older = json!({"if":schema.get("if"),"then":schema.get("then"),"else":schema.get("else")});
    let required = json!({"$anchor":"terrainRequirementsNode","anyOf":[
        field("kind",field("required_features",json!({"type":"array","minItems":1}))),
        field("kind",contains("children",json!({"$ref":"#terrainRequirementsNode"})))
    ]});
    schema.insert("if".into(), contains("pages", contains("items", required)));
    schema.insert(
        "then".into(),
        field(
            "schema_version",
            json!({"const":TERRAIN_REQUIREMENTS_SCHEMA_VERSION}),
        ),
    );
    schema.insert("else".into(), older);
    variants.push(json!({"properties":{"schema_version":{"const":TERRAIN_REQUIREMENTS_SCHEMA_VERSION}},"required":["pages"]}));
    let older = json!({"if":schema.get("if"),"then":schema.get("then"),"else":schema.get("else")});
    schema.insert("if".into(), json!({"required":["publish_profiles"]}));
    schema.insert(
        "then".into(),
        field(
            "schema_version",
            json!({"const":PUBLISH_PROFILE_SCHEMA_VERSION}),
        ),
    );
    schema.insert("else".into(), older);
    variants.push(json!({"properties":{"schema_version":{"const":PUBLISH_PROFILE_SCHEMA_VERSION}},"required":["publish_profiles"]}));
    schema.insert("oneOf".into(), readers);
}

/// Opaque additive fields. Only the wire reader can populate the map, so
/// document edits cannot inject a second copy of a known property.
#[derive(Debug, Clone, Default)]
pub struct UnknownProjectFields(BTreeMap<String, Box<RawValue>>);

impl PartialEq for UnknownProjectFields {
    fn eq(&self, other: &Self) -> bool {
        self.0
            .iter()
            .map(|(k, v)| (k, v.get()))
            .eq(other.0.iter().map(|(k, v)| (k, v.get())))
    }
}

#[derive(Debug, Clone, PartialEq, schemars::JsonSchema)]
#[schemars(transform = project_reader_schema)]
pub struct Project {
    #[schemars(range(min = 6, max = 40))]
    pub schema_version: u32,
    /// Stable document identity (schema 5).
    pub document_id: DocumentId,
    /// The document this one was copied from by Save As, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_document_id: Option<DocumentId>,
    /// Project revision: +1 on every committed change, undo and redo
    /// (`command::History`). Never bumped by a no-op or a read.
    pub revision: u64,
    pub name: String,
    /// Map CRS. Every layer is reprojected into it on the fly.
    pub crs: Crs,
    pub view: View,
    pub layers: Vec<Layer>,
    /// Named terrain compositions in authoring order, independent of pages.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(length(min = 1))]
    pub scenes: Vec<crate::scene::Scene>,
    /// Saved references only. Older documents omit this field.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(length(max = 512))]
    pub catalog_sources: Vec<crate::catalog_library::SavedSource>,
    /// Project-owned, undoable user terrain presets.
    pub terrain_presets: BTreeMap<String, TerrainPreset>,
    /// The project's pages, in page order (schema 6, #837): each with its
    /// own artwork. Empty for a map without pages.
    pub pages: Vec<Page>,
    /// The document's colour swatches (#854): named sRGB, CMYK and spot
    /// colours artwork paints are applied from. Omitted from the file when
    /// empty, so a document without swatches is written as before.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub swatches: Vec<Swatch>,
    /// The document's colour settings (#860): working RGB and CMYK
    /// profiles and the rendering intent. Omitted from the file while they
    /// are the defaults, so a document that never set them is written as
    /// before.
    #[serde(default, skip_serializing_if = "DocumentColor::is_default")]
    pub color: DocumentColor,
    /// The document's paragraph and character styles (#867). Omitted from
    /// the file when empty, so a document without styles is written as
    /// before.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub text_styles: Vec<TextStyle>,
    /// Shared artwork definitions, drawn through symbol instances.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub symbols: Vec<crate::art::symbols::SymbolDefinition>,
    /// Named appearances for linked or independent application.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub graphic_styles: Vec<crate::art::symbols::GraphicStyle>,
    /// Declared terrain visibility assumptions. Older documents have no declaration.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visibility: Option<VisibilitySettings>,
    /// The declared horizontal measurement method and ground-unit settings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub measurement_policy: Option<crate::measurement::MeasurementPolicy>,
    /// Named, reusable delivery contracts saved by the document author.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub export_presets: BTreeMap<String, crate::print_preset::ExportPreset>,
    /// Named destinations for published maps, in authoring order (PM-21).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(length(min = 1, max = 128))]
    pub publish_profiles: Vec<PublishProfile>,
    #[schemars(skip)]
    pub unknown_fields: UnknownProjectFields,
}

// A single version gate covers package loading, native document JSON, session
// replacement, raw serde and command payloads. The package reader also
// checks the manifest's version and optional consistency stamp before open.
#[derive(Deserialize)]
struct ProjectWire {
    schema_version: u32,
    #[serde(default)]
    document_id: Option<DocumentId>,
    #[serde(default)]
    parent_document_id: Option<DocumentId>,
    #[serde(default)]
    revision: Option<u64>,
    name: String,
    crs: Crs,
    view: View,
    layers: Vec<Layer>,
    #[serde(default)]
    scenes: Vec<crate::scene::Scene>,
    #[serde(default)]
    catalog_sources: Vec<crate::catalog_library::SavedSource>,
    #[serde(default)]
    terrain_presets: BTreeMap<String, TerrainPreset>,
    #[serde(default)]
    pages: Vec<Page>,
    #[serde(default)]
    swatches: Vec<Swatch>,
    #[serde(default)]
    color: DocumentColor,
    #[serde(default)]
    text_styles: Vec<TextStyle>,
    #[serde(default)]
    symbols: Vec<crate::art::symbols::SymbolDefinition>,
    #[serde(default)]
    graphic_styles: Vec<crate::art::symbols::GraphicStyle>,
    #[serde(default)]
    visibility: Option<VisibilitySettings>,
    #[serde(default)]
    measurement_policy: Option<crate::measurement::MeasurementPolicy>,
    #[serde(default)]
    export_presets: BTreeMap<String, crate::print_preset::ExportPreset>,
    #[serde(default)]
    publish_profiles: Vec<PublishProfile>,
    #[serde(flatten)]
    unknown_fields: BTreeMap<String, serde_json::Value>,
}
impl<'de> Deserialize<'de> for Project {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let mut value = serde_json::Value::deserialize(deserializer)?;
        let version = value
            .get("schema_version")
            .and_then(serde_json::Value::as_u64)
            .ok_or_else(|| serde::de::Error::custom("missing/invalid project schema_version"))?;
        if !supported_schema_version(version) {
            return Err(serde::de::Error::custom(format!(
                "unsupported project schema version {version}; supported versions are {SUPPORTED_SCHEMA_VERSIONS}"
            )));
        }
        fn migrate_layers(value: &mut serde_json::Value, depth: usize) -> Result<(), String> {
            if depth > 128 {
                return Err("layer nesting exceeds 128".into());
            }
            let layers = value
                .as_array_mut()
                .ok_or("layers/children must be arrays")?;
            for layer in layers {
                match layer.get("type").and_then(serde_json::Value::as_str) {
                    Some("group") => migrate_layers(
                        layer.get_mut("children").ok_or("group missing children")?,
                        depth + 1,
                    )?,
                    Some("terrain") => {
                        if layer.get("document").is_some() {
                            return Err(
                                "schema 1 terrain cannot contain a versioned document".into()
                            );
                        }
                        let source: RasterSource = serde_json::from_value(
                            layer
                                .get("source")
                                .cloned()
                                .ok_or("legacy terrain missing source")?,
                        )
                        .map_err(|e| e.to_string())?;
                        let pipeline: LegacyTerrainPipeline = serde_json::from_value(
                            layer
                                .get("pipeline")
                                .cloned()
                                .ok_or("legacy terrain missing pipeline")?,
                        )
                        .map_err(|e| e.to_string())?;
                        let document = TerrainDocument::from_legacy(source, pipeline);
                        let object = layer.as_object_mut().ok_or("layer must be an object")?;
                        object.remove("source");
                        object.remove("pipeline");
                        object.insert(
                            "document".into(),
                            serde_json::to_value(document).map_err(|e| e.to_string())?,
                        );
                    }
                    _ => {}
                }
            }
            Ok(())
        }
        if version < 4 {
            fn reject_new_lineage(layers: &serde_json::Value, depth: usize) -> Result<(), String> {
                if depth > 128 {
                    return Err("layer nesting exceeds 128".into());
                }
                for layer in layers.as_array().ok_or("layers/children must be arrays")? {
                    if layer.get("source").and_then(|s| s.get("derived")).is_some() {
                        return Err(
                            "project schema before 4 cannot contain derived terrain lineage".into(),
                        );
                    }
                    if let Some(children) = layer.get("children") {
                        reject_new_lineage(children, depth + 1)?;
                    }
                }
                Ok(())
            }
            reject_new_lineage(
                value
                    .get("layers")
                    .ok_or_else(|| serde::de::Error::custom("missing layers"))?,
                0,
            )
            .map_err(serde::de::Error::custom)?;
        }
        if version < 5
            && ["document_id", "parent_document_id", "revision"]
                .iter()
                .any(|key| value.get(key).is_some())
        {
            return Err(serde::de::Error::custom(
                "project schema before 5 cannot contain document_id, parent_document_id or revision",
            ));
        }
        if version < 6 && value.get("pages").is_some() {
            return Err(serde::de::Error::custom(
                "project schema before 6 cannot contain pages",
            ));
        }
        if let Some(scenes) = value.get("scenes").and_then(|v| v.as_array()) {
            for profiles in scenes.iter().filter_map(|scene| scene.get("profiles")) {
                if version < u64::from(SCENE_PROFILE_SCHEMA_VERSION)
                    || profiles.as_array().is_none_or(Vec::is_empty)
                {
                    return Err(serde::de::Error::custom(
                        "scene publishing profiles require reader 36 and a nonempty list",
                    ));
                }
            }
            for features in scenes.iter().filter_map(|scene| scene.get("features")) {
                if version < u64::from(SCENE_FEATURE_SCHEMA_VERSION)
                    || features.as_array().is_none_or(Vec::is_empty)
                {
                    return Err(serde::de::Error::custom(
                        "scene features require reader 35 and a nonempty list",
                    ));
                }
            }
            for appearance in scenes.iter().filter_map(|scene| scene.get("appearance")) {
                if version < u64::from(SCENE_APPEARANCE_SCHEMA_VERSION) || appearance.is_null() {
                    return Err(serde::de::Error::custom(
                        "scene appearance requires reader 34 and a nonempty object",
                    ));
                }
            }
            for view_set in scenes.iter().filter_map(|scene| scene.get("views")) {
                if version < u64::from(SCENE_VIEW_SCHEMA_VERSION) || view_set.is_null() {
                    return Err(serde::de::Error::custom(
                        "saved view registry requires project schema 33 and a nonempty object",
                    ));
                }
            }
        }
        if version < u64::from(SCENE_SCHEMA_VERSION) && value.get("scenes").is_some() {
            return Err(serde::de::Error::custom(
                "stored 3D scenes require project schema 32",
            ));
        }
        if value
            .get("scenes")
            .and_then(serde_json::Value::as_array)
            .is_some_and(Vec::is_empty)
        {
            return Err(serde::de::Error::custom("omit an empty list of scenes"));
        }
        if version < u64::from(PUBLISH_PROFILE_SCHEMA_VERSION)
            && value.get("publish_profiles").is_some()
        {
            return Err(serde::de::Error::custom(
                "stored publish profiles require project schema 40",
            ));
        }
        if value.get("export_presets").is_some() && version < u64::from(PRINT_PRESET_SCHEMA_VERSION)
        {
            return Err(serde::de::Error::custom(
                "stored export presets require schema 16",
            ));
        }
        if let Some(policy) = value.get("measurement_policy") {
            if version < u64::from(MEASUREMENT_SCHEMA_VERSION) {
                return Err(serde::de::Error::custom(
                    "a stored measurement policy requires schema 9",
                ));
            }
            if !policy.is_object() {
                return Err(serde::de::Error::custom(
                    "measurement_policy must be a policy object",
                ));
            }
        }
        if value.get("visibility").is_some_and(|v| !v.is_object()) {
            return Err(serde::de::Error::custom(
                "visibility must be a declaration object",
            ));
        }
        if version < u64::from(VISIBILITY_SCHEMA_VERSION) && value.get("visibility").is_some() {
            return Err(serde::de::Error::custom(
                "project schema before 7 cannot contain visibility assumptions",
            ));
        }
        if version < 3 && value.get("terrain_presets").is_some() {
            return Err(serde::de::Error::custom(
                "project schema before 3 cannot contain terrain_presets",
            ));
        }
        if version == 1 {
            migrate_layers(
                value
                    .get_mut("layers")
                    .ok_or_else(|| serde::de::Error::custom("missing layers"))?,
                0,
            )
            .map_err(serde::de::Error::custom)?;
        }
        value["schema_version"] = version.max(u64::from(BASE_SCHEMA_VERSION)).into();
        let wire: ProjectWire = serde_json::from_value(value).map_err(serde::de::Error::custom)?;
        // Before schema 5 a project had no identity or revision: it gets a
        // fresh id and starts at revision 0, and is written back as the
        // current schema. Before schema 6 it had no pages: it gets none.
        let (document_id, revision) = if version < 5 {
            (DocumentId::new(), 0)
        } else {
            (
                wire.document_id
                    .ok_or_else(|| serde::de::Error::missing_field("document_id"))?,
                wire.revision
                    .ok_or_else(|| serde::de::Error::missing_field("revision"))?,
            )
        };
        let project = Project {
            schema_version: wire.schema_version,
            document_id,
            parent_document_id: wire.parent_document_id,
            revision,
            name: wire.name,
            crs: wire.crs,
            view: wire.view,
            layers: wire.layers,
            scenes: wire.scenes,
            catalog_sources: wire.catalog_sources,
            terrain_presets: wire.terrain_presets,
            pages: wire.pages,
            swatches: wire.swatches,
            color: wire.color,
            text_styles: wire.text_styles,
            symbols: wire.symbols,
            graphic_styles: wire.graphic_styles,
            visibility: wire.visibility,
            measurement_policy: wire.measurement_policy,
            export_presets: wire.export_presets,
            publish_profiles: wire.publish_profiles,
            unknown_fields: UnknownProjectFields(
                wire.unknown_fields
                    .into_iter()
                    .map(|(key, value)| {
                        serde_json::value::to_raw_value(&value).map(|raw| (key, raw))
                    })
                    .collect::<Result<_, _>>()
                    .map_err(serde::de::Error::custom)?,
            ),
        };
        project
            .validate_terrain_storage()
            .map_err(serde::de::Error::custom)?;
        Ok(project)
    }
}
impl Serialize for Project {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.validate_terrain_storage()
            .map_err(serde::ser::Error::custom)?;
        #[derive(Serialize)]
        struct Wire<'a> {
            schema_version: u32,
            document_id: DocumentId,
            #[serde(skip_serializing_if = "Option::is_none")]
            parent_document_id: Option<DocumentId>,
            revision: u64,
            name: &'a str,
            crs: &'a Crs,
            view: &'a View,
            layers: &'a [Layer],
            #[serde(skip_serializing_if = "<[crate::scene::Scene]>::is_empty")]
            scenes: &'a [crate::scene::Scene],
            #[serde(skip_serializing_if = "<[crate::catalog_library::SavedSource]>::is_empty")]
            catalog_sources: &'a [crate::catalog_library::SavedSource],
            terrain_presets: &'a BTreeMap<String, TerrainPreset>,
            pages: &'a [Page],
            #[serde(skip_serializing_if = "<[Swatch]>::is_empty")]
            swatches: &'a [Swatch],
            #[serde(skip_serializing_if = "DocumentColor::is_default")]
            color: &'a DocumentColor,
            #[serde(skip_serializing_if = "<[TextStyle]>::is_empty")]
            text_styles: &'a [TextStyle],
            #[serde(skip_serializing_if = "<[crate::art::symbols::SymbolDefinition]>::is_empty")]
            symbols: &'a [crate::art::symbols::SymbolDefinition],
            #[serde(skip_serializing_if = "<[crate::art::symbols::GraphicStyle]>::is_empty")]
            graphic_styles: &'a [crate::art::symbols::GraphicStyle],
            #[serde(skip_serializing_if = "Option::is_none")]
            visibility: Option<&'a VisibilitySettings>,
            #[serde(skip_serializing_if = "Option::is_none")]
            measurement_policy: Option<&'a crate::measurement::MeasurementPolicy>,
            #[serde(skip_serializing_if = "BTreeMap::is_empty")]
            export_presets: &'a BTreeMap<String, crate::print_preset::ExportPreset>,
            #[serde(skip_serializing_if = "<[PublishProfile]>::is_empty")]
            publish_profiles: &'a [PublishProfile],
            #[serde(flatten)]
            unknown_fields: &'a BTreeMap<String, Box<RawValue>>,
        }
        Wire {
            schema_version: self.schema_version,
            document_id: self.document_id,
            parent_document_id: self.parent_document_id,
            revision: self.revision,
            name: &self.name,
            crs: &self.crs,
            view: &self.view,
            layers: &self.layers,
            scenes: &self.scenes,
            catalog_sources: &self.catalog_sources,
            terrain_presets: &self.terrain_presets,
            pages: &self.pages,
            swatches: &self.swatches,
            color: &self.color,
            text_styles: &self.text_styles,
            symbols: &self.symbols,
            graphic_styles: &self.graphic_styles,
            visibility: self.visibility.as_ref(),
            measurement_policy: self.measurement_policy.as_ref(),
            export_presets: &self.export_presets,
            publish_profiles: &self.publish_profiles,
            unknown_fields: &self.unknown_fields.0,
        }
        .serialize(serializer)
    }
}

impl Project {
    pub(crate) fn required_schema_version(&self) -> u32 {
        if !self.publish_profiles.is_empty() {
            return PUBLISH_PROFILE_SCHEMA_VERSION;
        }
        if let Some(version) = self
            .resource_nodes()
            .filter(|node| matches!(node.kind, crate::art::ArtKind::TerrainFrame { .. }))
            .map(|node| node.required_reader())
            .max()
        {
            return version;
        }
        if self.scenes.iter().any(|scene| !scene.profiles.is_empty()) {
            return SCENE_PROFILE_SCHEMA_VERSION;
        }
        if self.scenes.iter().any(|scene| !scene.features.is_empty()) {
            return SCENE_FEATURE_SCHEMA_VERSION;
        }
        if self.scenes.iter().any(|scene| scene.appearance.is_some()) {
            return SCENE_APPEARANCE_SCHEMA_VERSION;
        }
        if self.scenes.iter().any(|scene| scene.views.is_some()) {
            return SCENE_VIEW_SCHEMA_VERSION;
        }
        if !self.scenes.is_empty() {
            return SCENE_SCHEMA_VERSION;
        }
        if !self.catalog_sources.is_empty() {
            return CATALOG_SCHEMA_VERSION;
        }
        if self
            .resource_nodes()
            .any(|node| node.route_profile.is_some())
        {
            return PROFILE_SCHEMA_VERSION;
        }
        if self.layers.iter().any(Layer::uses_coverage) {
            return COVERAGE_SCHEMA_VERSION;
        }
        if self.layers.iter().any(Layer::has_sampled_points) {
            return RASTER_SAMPLE_SCHEMA_VERSION;
        }
        if self.layers.iter().any(Layer::uses_editable) {
            return EDITABLE_SCHEMA_VERSION;
        }
        if self.layers.iter().any(Layer::has_prepared_raster) {
            return RASTER_PREPARATION_SCHEMA_VERSION;
        }
        if self.layers.iter().any(Layer::has_local_file) {
            return LOCAL_SCHEMA_VERSION;
        }
        if self.layers.iter().any(Layer::uses_label_styles) {
            return LABEL_STYLE_SCHEMA_VERSION;
        }
        fn thematic(layer: &Layer) -> bool {
            layer.thematic.is_some()
                || layer
                    .children()
                    .is_some_and(|children| children.iter().any(thematic))
        }
        if self.layers.iter().any(thematic) {
            return THEMATIC_SCHEMA_VERSION;
        }
        if self
            .layers
            .iter()
            .any(|l| l.required_reader() == DERIVED_SCHEMA_VERSION)
        {
            return DERIVED_SCHEMA_VERSION;
        }
        if self.pages.iter().flat_map(|p| crate::art::group::all_nodes(&p.items)).any(|n|
            matches!(&n.kind, crate::art::ArtKind::Frame { view, .. } if !view.extent_indicators.is_empty())) {
            return INDICATOR_SCHEMA_VERSION;
        }
        if self.resource_nodes().any(|n| {
            matches!(
                n.kind,
                crate::art::ArtKind::Ellipse { .. }
                    | crate::art::ArtKind::Polygon { .. }
                    | crate::art::ArtKind::Star { .. }
                    | crate::art::ArtKind::Line { .. }
            )
        }) {
            return SHAPE_SCHEMA_VERSION;
        }
        if self
            .resource_nodes()
            .map(|n| &n.appearance)
            .chain(self.graphic_styles.iter().map(|s| &s.appearance))
            .any(|a| {
                a.paints().any(|p| {
                    p.gradient()
                        .is_some_and(|g| g.stops.iter().any(|s| s.swatch.is_some()))
                })
            })
        {
            return STOP_LINK_SCHEMA_VERSION;
        }
        if !self.symbols.is_empty() || !self.graphic_styles.is_empty() {
            return LIBRARY_SCHEMA_VERSION;
        }
        let declarations = if self.measurement_policy.is_some() {
            MEASUREMENT_SCHEMA_VERSION
        } else if self.visibility.is_some() {
            VISIBILITY_SCHEMA_VERSION
        } else {
            BASE_SCHEMA_VERSION
        };
        self.layers
            .iter()
            .map(Layer::required_reader)
            .chain(
                self.pages
                    .iter()
                    .flat_map(|p| p.items.iter().map(crate::art::ArtNode::required_reader)),
            )
            .fold(declarations, u32::max)
            .max(if self.export_presets.is_empty() {
                BASE_SCHEMA_VERSION
            } else {
                PRINT_PRESET_SCHEMA_VERSION
            })
    }

    pub fn refresh_schema_version(&mut self) {
        self.schema_version = self.required_schema_version();
    }

    /// Replace a detached capture's layer tree and retain its reader requirements.
    pub fn replace_layers(&mut self, layers: Vec<Layer>) {
        self.layers = layers;
        self.refresh_schema_version();
    }

    /// Validate before any project publication, replacement or package write.
    pub fn validate_terrain_storage(&self) -> Result<(), String> {
        crate::catalog_library::validate_sources(&self.catalog_sources)?;
        crate::scene::validate_scenes(&self.scenes)?;
        validate_profiles(&self.publish_profiles)?;
        let required = self.required_schema_version();
        if self.schema_version != required {
            return Err(format!(
                "project schema version {} does not match its saved declarations, layers, artwork, export presets and publish profiles (expected {required})",
                self.schema_version
            ));
        }
        if !self.view.extent.is_valid() {
            return Err(
                "view extent must have finite increasing bounds and finite dimensions".into(),
            );
        }
        for layer in &self.layers {
            layer.validate_terrain_storage()?;
        }
        if required >= DERIVED_SCHEMA_VERSION {
            crate::derived::validate_identities(&self.layers)?;
        }
        for (name, preset) in &self.terrain_presets {
            if name.trim().is_empty()
                || name.len() > 256
                || name.chars().any(char::is_control)
                || name != &preset.id
            {
                return Err(
                    "terrain preset names must match their IDs and contain 1–256 printable bytes"
                        .into(),
                );
            }
            preset.validate().map_err(|errors| {
                errors
                    .into_iter()
                    .map(|e| e.to_string())
                    .collect::<Vec<_>>()
                    .join("; ")
            })?;
        }
        crate::print_preset::validate_presets(&self.export_presets)?;
        if let Some(policy) = &self.measurement_policy {
            policy.validate()?;
        }
        if let Some(visibility) = &self.visibility {
            visibility.validate().map_err(|e| e.to_string())?;
        }
        validate_pages(&self.pages)?;
        validate_swatches(&self.swatches)?;
        validate_links(&self.pages, &self.swatches)?;
        self.color.validate()?;
        validate_text_styles(&self.text_styles).map_err(|e| e.message)?;
        validate_text_style_links(&self.pages, &self.text_styles)?;
        self.validate_library()?;
        Ok(())
    }

    /// The stored version follows the minimum reader required by this edit.
    /// Removing a declaration retains the minimum required by the layer tree.
    pub(crate) fn set_visibility(&mut self, visibility: Option<VisibilitySettings>) {
        self.visibility = visibility;
        self.refresh_schema_version();
    }

    pub(crate) fn set_measurement_policy(
        &mut self,
        policy: Option<crate::measurement::MeasurementPolicy>,
    ) {
        self.measurement_policy = policy;
        self.refresh_schema_version();
    }

    pub fn new(name: impl Into<String>) -> Self {
        Project {
            schema_version: BASE_SCHEMA_VERSION,
            document_id: DocumentId::new(),
            parent_document_id: None,
            revision: 0,
            name: name.into(),
            crs: Crs::default(),
            view: View::default(),
            layers: Vec::new(),
            scenes: Vec::new(),
            catalog_sources: Vec::new(),
            terrain_presets: BTreeMap::new(),
            pages: Vec::new(),
            swatches: Vec::new(),
            color: DocumentColor::default(),
            text_styles: Vec::new(),
            symbols: Vec::new(),
            graphic_styles: Vec::new(),
            visibility: None,
            measurement_policy: None,
            export_presets: BTreeMap::new(),
            publish_profiles: Vec::new(),
            unknown_fields: UnknownProjectFields::default(),
        }
    }

    pub fn to_json(&self) -> serde_json::Result<String> {
        serde_json::to_string_pretty(self)
    }

    /// Read a project from its JSON (`project.json`): the one gate every
    /// package load, document replacement and native read goes through.
    ///
    /// Artwork groups nest up to `MAX_GROUP_DEPTH` deep (#855) and each
    /// level is three JSON levels (`node`, `kind`, `children`), so a valid
    /// project nests deeper than serde_json's default guard of 128. The text
    /// is scanned first and refused past [`MAX_PROJECT_JSON_DEPTH`]; only
    /// then is the guard lifted, so the recursion stays bounded.
    pub fn from_json(json: &str) -> serde_json::Result<Self> {
        let depth = json_depth(json);
        if depth > MAX_PROJECT_JSON_DEPTH {
            return Err(serde::de::Error::custom(format!(
                "project JSON nests {depth} levels deep; at most {MAX_PROJECT_JSON_DEPTH} are read"
            )));
        }
        let mut deserializer = serde_json::Deserializer::from_str(json);
        deserializer.disable_recursion_limit();
        let mut project = Project::deserialize(&mut deserializer)?;
        deserializer.end()?;
        // A serde Value can round an unfamiliar number. Retain its original
        // wire spelling, including nested objects, only for unknown fields.
        if !project.unknown_fields.0.is_empty() {
            let raw: BTreeMap<String, &RawValue> = serde_json::from_str(json)?;
            for (name, value) in &mut project.unknown_fields.0 {
                *value = (*raw
                    .get(name)
                    .ok_or_else(|| serde::de::Error::custom("missing extension value"))?)
                .to_owned();
            }
        }
        Ok(project)
    }

    pub fn unknown_keys(&self) -> impl Iterator<Item = &String> {
        self.unknown_fields.0.keys()
    }

    pub fn layer(&self, id: LayerId) -> Option<&Layer> {
        self.layers.iter().find_map(|l| l.find(id))
    }

    pub fn layer_mut(&mut self, id: LayerId) -> Option<&mut Layer> {
        self.layers.iter_mut().find_map(|l| l.find_mut(id))
    }

    /// Index of a top-level layer.
    pub fn layer_index(&self, id: LayerId) -> Option<usize> {
        self.layers.iter().position(|l| l.id == id)
    }

    /// Where a layer is, at any depth: its parent group (`None` at the top
    /// level) and its index among its siblings.
    pub fn locate(&self, id: LayerId) -> Option<(Option<LayerId>, usize)> {
        fn search(
            layers: &[Layer],
            parent: Option<LayerId>,
            id: LayerId,
        ) -> Option<(Option<LayerId>, usize)> {
            layers.iter().enumerate().find_map(|(i, l)| {
                if l.id == id {
                    Some((parent, i))
                } else {
                    search(l.children()?, Some(l.id), id)
                }
            })
        }
        search(&self.layers, None, id)
    }

    /// The top-level layers (`parent` `None`) or a group's children; `None`
    /// when `parent` is not in the project or not a group.
    pub fn children_of(&self, parent: Option<LayerId>) -> Option<&Vec<Layer>> {
        match parent {
            None => Some(&self.layers),
            Some(p) => self.layer(p)?.children(),
        }
    }

    pub fn children_of_mut(&mut self, parent: Option<LayerId>) -> Option<&mut Vec<Layer>> {
        match parent {
            None => Some(&mut self.layers),
            Some(p) => self.layer_mut(p)?.children_mut(),
        }
    }

    /// Take a layer, with its children if it is a group, out of the tree,
    /// wherever it is.
    pub fn detach(&mut self, id: LayerId) -> Option<Layer> {
        let (parent, index) = self.locate(id)?;
        let removed = self.children_of_mut(parent)?.remove(index);
        if self.schema_version > BASE_SCHEMA_VERSION
            && removed.required_reader() == self.schema_version
        {
            self.refresh_schema_version();
        }
        Some(removed)
    }

    /// Insert `layer` at `index` (clamped to the end) among the top-level
    /// layers (`parent` `None`) or a group's children. Hands the layer back
    /// when `parent` is not in the project or not a group.
    pub fn attach(
        &mut self,
        parent: Option<LayerId>,
        index: usize,
        layer: Layer,
    ) -> Result<(), Box<Layer>> {
        let reader = layer.required_reader();
        match self.children_of_mut(parent) {
            Some(children) => {
                children.insert(index.min(children.len()), layer);
                self.schema_version = self.schema_version.max(reader);
                Ok(())
            }
            None => Err(Box::new(layer)),
        }
    }

    /// The layer and the groups it is in, innermost first; empty when the
    /// layer is not in the project.
    pub fn lineage(&self, id: LayerId) -> Vec<&Layer> {
        fn search<'a>(layers: &'a [Layer], id: LayerId, out: &mut Vec<&'a Layer>) -> bool {
            for l in layers {
                if l.id == id || l.children().is_some_and(|c| search(c, id, out)) {
                    out.push(l);
                    return true;
                }
            }
            false
        }
        let mut out = Vec::new();
        search(&self.layers, id, &mut out);
        out
    }

    /// What keeps a layer from being edited: the layer itself when it is
    /// locked, else the innermost locked group it is in.
    pub fn lock_holder(&self, id: LayerId) -> Option<&Layer> {
        self.lineage(id).into_iter().find(|l| l.locked)
    }

    /// What makes the assistant ask before changing a layer: the layer
    /// itself when it is protected from the assistant, else the innermost
    /// protected group it is in.
    pub fn assistant_protection_holder(&self, id: LayerId) -> Option<&Layer> {
        self.lineage(id).into_iter().find(|l| l.assistant_protected)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct View {
    /// Visible extent in map CRS units.
    pub extent: Bbox,
    pub rotation_deg: f64,
}

impl Default for View {
    fn default() -> Self {
        const HALF_WORLD: f64 = 20_037_508.342_789_244;
        View {
            extent: Bbox::new(-HALF_WORLD, -HALF_WORLD, HALF_WORLD, HALF_WORLD),
            rotation_deg: 0.0,
        }
    }
}

/// A layer of the map, or a group of them. Layers draw in order, first at
/// the bottom; a group draws its children into one layer that its opacity
/// and blend mode then apply to.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Layer {
    pub id: LayerId,
    pub name: String,
    #[serde(default = "default_true")]
    pub visible: bool,
    #[serde(default = "default_opacity")]
    pub opacity: f32,
    /// How the layer composites onto what is drawn below it.
    #[serde(default, skip_serializing_if = "BlendMode::is_normal")]
    pub blend: BlendMode,
    /// A locked layer (or anything in a locked group) can be shown, hidden
    /// and unlocked, but not edited, moved or removed; see
    /// [`Project::lock_holder`].
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub locked: bool,
    /// The assistant asks the user before changing this layer (or anything
    /// in a protected group); the user's own edits are unaffected. See
    /// [`Project::assistant_protection_holder`].
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub assistant_protected: bool,
    /// Scale range, as scale denominators (the `N` of 1 : `N`): the layer
    /// draws only while the map scale is between 1 : `min_scale` (the most
    /// zoomed in) and 1 : `max_scale` (the most zoomed out), inclusive. `None`
    /// leaves that end open.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_scale: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_scale: Option<f64>,
    /// Where the layer's data came from (#57): the catalog's source record
    /// for a layer an acquisition added; `None` otherwise. Packages written
    /// before #57 have no such field and load with `None`. Written as
    /// `provenance`, because the vector and raster kinds, flattened into the
    /// same object, already write their data source as `source`.
    #[serde(
        default,
        rename = "provenance",
        skip_serializing_if = "Option::is_none"
    )]
    pub source: Option<crate::LayerSource>,
    /// A managed spatial result, stored with its layer for Undo and deletion.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub derived_result: Option<Box<crate::derived::DerivedDescriptor>>,
    /// Named geometry-only render variants on this authoritative layer.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub coverage: Vec<crate::coverage::CoverageVariant>,
    /// Fill, stroke, hidden and offset overrides of single features (#876),
    /// layer-wide or for one map frame, keyed by the source's feature key;
    /// see [`FeatureOverrides`]. Vector layers only. Omitted when empty.
    #[serde(default, skip_serializing_if = "FeatureOverrides::is_empty")]
    pub feature_overrides: FeatureOverrides,
    /// Saved break points and the generating rule for a classified vector table.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thematic: Option<Box<crate::thematic::Binding>>,
    /// Composited on the layer’s drawn features and imagery. Placed map labels draw above these effects.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub effects: Vec<crate::art::Effect>,
    #[serde(flatten)]
    pub kind: LayerKind,
}

fn default_true() -> bool {
    true
}

fn default_opacity() -> f32 {
    1.0
}

impl Layer {
    pub fn new(name: impl Into<String>, kind: LayerKind) -> Self {
        Layer {
            id: LayerId::new(),
            name: name.into(),
            visible: true,
            opacity: 1.0,
            blend: BlendMode::Normal,
            locked: false,
            assistant_protected: false,
            min_scale: None,
            max_scale: None,
            source: None,
            derived_result: None,
            coverage: vec![],
            feature_overrides: FeatureOverrides::default(),
            thematic: None,
            effects: Vec::new(),
            kind,
        }
    }

    /// Whether the layer draws at the map scale 1 : `scale_denominator`
    /// (see [`Layer::min_scale`]).
    pub fn shows_at_scale(&self, scale_denominator: f64) -> bool {
        self.min_scale.is_none_or(|min| scale_denominator >= min)
            && self.max_scale.is_none_or(|max| scale_denominator <= max)
    }

    pub fn is_group(&self) -> bool {
        matches!(self.kind, LayerKind::Group { .. })
    }

    /// A group's children; `None` for other layers.
    pub fn children(&self) -> Option<&Vec<Layer>> {
        match &self.kind {
            LayerKind::Group { children } => Some(children),
            _ => None,
        }
    }

    pub fn children_mut(&mut self) -> Option<&mut Vec<Layer>> {
        match &mut self.kind {
            LayerKind::Group { children } => Some(children),
            _ => None,
        }
    }

    pub fn vector(name: impl Into<String>, source: VectorSource, style: VectorStyle) -> Self {
        Self::new(
            name,
            LayerKind::Vector {
                source,
                style,
                label_overrides: BTreeMap::new(),
            },
        )
    }

    pub fn raster(name: impl Into<String>, source: RasterSource, style: RasterStyle) -> Self {
        Self::new(name, LayerKind::Raster { source, style })
    }

    pub fn group(name: impl Into<String>, children: Vec<Layer>) -> Self {
        Self::new(name, LayerKind::Group { children })
    }

    fn uses_coverage(&self) -> bool {
        !self.coverage.is_empty()
            || self
                .children()
                .is_some_and(|c| c.iter().any(Self::uses_coverage))
    }

    fn has_sampled_points(&self) -> bool {
        self.derived_result
            .as_ref()
            .is_some_and(|d| d.recipe.sample().is_some())
            || self
                .children()
                .is_some_and(|layers| layers.iter().any(Self::has_sampled_points))
    }
    fn uses_editable(&self) -> bool {
        self.derived_result
            .as_ref()
            .is_some_and(|d| matches!(d.recipe, crate::derived::DerivedRecipe::EditableV1 { .. }))
            || self
                .children()
                .is_some_and(|children| children.iter().any(Self::uses_editable))
    }
    fn has_prepared_raster(&self) -> bool {
        matches!(
            self.source,
            Some(crate::LayerSource::RasterPreparationV1 { .. })
        ) || self
            .children()
            .is_some_and(|c| c.iter().any(Self::has_prepared_raster))
    }
    fn has_local_file(&self) -> bool {
        matches!(self.source, Some(crate::LayerSource::LocalFileV1 { .. }))
            || self
                .children()
                .is_some_and(|c| c.iter().any(Self::has_local_file))
    }

    fn uses_label_styles(&self) -> bool {
        match &self.kind {
            LayerKind::Group {children} => children.iter().any(Self::uses_label_styles),
            LayerKind::Vector {style,..} => style.rules.iter().flat_map(|rule| &rule.symbol.layers).any(|layer|
                matches!(layer, crate::SymbolLayer::Label(label) if label.shield.is_some() || label.suppress_duplicates)
            ),
            _ => false,
        }
    }

    /// Highest-feature reader needed to preserve this subtree on attach or detach.
    fn required_reader(&self) -> u32 {
        if self.uses_coverage() {
            return COVERAGE_SCHEMA_VERSION;
        }
        if self.has_sampled_points() {
            return RASTER_SAMPLE_SCHEMA_VERSION;
        }
        if self.uses_editable() {
            return EDITABLE_SCHEMA_VERSION;
        }
        if self.has_prepared_raster() {
            return RASTER_PREPARATION_SCHEMA_VERSION;
        }
        if self.has_local_file() {
            return LOCAL_SCHEMA_VERSION;
        }
        if self.uses_label_styles() {
            return LABEL_STYLE_SCHEMA_VERSION;
        }
        if self.derived_result.is_some() {
            return DERIVED_SCHEMA_VERSION;
        }
        if self.feature_overrides.geometries().next().is_some() {
            return REPRESENTATION_SCHEMA_VERSION;
        }
        let own = if !self.effects.is_empty() {
            LAYER_EFFECT_SCHEMA_VERSION
        } else if matches!(
            self.source,
            Some(crate::LayerSource::TerrainSurfaceV1 { .. })
        ) {
            TERRAIN_SURFACE_SCHEMA_VERSION
        } else {
            BASE_SCHEMA_VERSION
        };
        self.children()
            .into_iter()
            .flatten()
            .map(Self::required_reader)
            .fold(own, u32::max)
    }

    pub fn validate_terrain_storage(&self) -> Result<(), String> {
        if let Some(crate::LayerSource::LocalFileV1 {
            file,
            driver,
            sublayer,
            sha256,
            selection,
        }) = &self.source
            && (!matches!(
                self.kind,
                LayerKind::Vector {
                    source: VectorSource::Table { .. },
                    ..
                } | LayerKind::Raster {
                    source: RasterSource::File { .. },
                    ..
                }
            ) || file.is_empty()
                || file.contains(['/', '\\'])
                || driver.is_empty()
                || sublayer.is_empty()
                || sha256.len() != 64
                || !sha256.bytes().all(|b| b.is_ascii_hexdigit())
                || !selection.is_object())
        {
            return Err("Invalid local intake provenance".into());
        }
        if let Some(binding) = &self.thematic {
            let LayerKind::Vector {
                source: VectorSource::Table { .. },
                style,
                ..
            } = &self.kind
            else {
                return Err("Thematic bindings require a vector table.".into());
            };
            binding.validate()?;
            if style.rules.len() != binding.classes.len() + 2 {
                return Err("The saved rules do not match the thematic class count.".into());
            }
        }
        crate::coverage::validate_layer(self)?;
        if let Some(derived) = &self.derived_result {
            derived.validate_for(self)?;
        } else if let LayerKind::Vector {
            source: VectorSource::Table { table, .. },
            ..
        } = &self.kind
            && table
                .get(..crate::derived::GENERATION_PREFIX.len())
                .is_some_and(|prefix| {
                    prefix.eq_ignore_ascii_case(crate::derived::GENERATION_PREFIX)
                })
        {
            return Err("a managed spatial table requires a derived descriptor".into());
        }
        if let Some(crate::LayerSource::RasterPreparationV1 { recipe, .. }) = &self.source {
            recipe.validate_for(self)?;
        }
        if let Some(crate::LayerSource::TerrainSurfaceV1 { recipe }) = &self.source {
            if !matches!(self.kind, LayerKind::Group { .. }) {
                return Err("terrain surface lineage belongs to a group".into());
            }
            recipe.validate()?;
        }
        crate::art::effects::validate_layer(&self.effects)
            .map_err(|e| format!("layer {}: {e}", self.id))?;
        self.feature_overrides
            .validate_for(&self.kind)
            .map_err(|e| format!("layer {}: {e}", self.id))?;
        if let LayerKind::Vector { style, .. } = &self.kind {
            for rule in &style.rules {
                for symbol in &rule.symbol.layers {
                    if let crate::style::SymbolLayer::Knockout(eraser) = symbol {
                        eraser
                            .validate(&rule.name)
                            .map_err(|e| format!("layer {}: {e}", self.id))?;
                    }
                }
            }
        }
        match &self.kind {
            LayerKind::Terrain { document } => {
                document
                    .validate_storage()
                    .map_err(|errors: Vec<TerrainDiagnostic>| {
                        format!(
                            "terrain layer {}: {}",
                            self.id,
                            errors
                                .iter()
                                .map(ToString::to_string)
                                .collect::<Vec<_>>()
                                .join("; ")
                        )
                    })
            }
            LayerKind::Vector {
                source:
                    VectorSource::Table {
                        table,
                        geometry_column,
                        crs,
                        derived: Some(derived),
                    },
                ..
            } => {
                derived.validate()?;
                if !table.starts_with("__carto_derived_") || geometry_column != "geom" {
                    return Err("derived vectors require an immutable internal generation table and geom column".into());
                }
                if *crs != derived.input.grid.crs {
                    return Err("derived vector CRS differs from its processing grid".into());
                }
                Ok(())
            }
            LayerKind::Group { children } => {
                for child in children {
                    child.validate_terrain_storage()?;
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }

    pub fn find(&self, id: LayerId) -> Option<&Layer> {
        if self.id == id {
            return Some(self);
        }
        match &self.kind {
            LayerKind::Group { children } => children.iter().find_map(|c| c.find(id)),
            _ => None,
        }
    }

    pub fn find_mut(&mut self, id: LayerId) -> Option<&mut Layer> {
        if self.id == id {
            return Some(self);
        }
        match &mut self.kind {
            LayerKind::Group { children } => children.iter_mut().find_map(|c| c.find_mut(id)),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum LayerKind {
    Vector {
        source: VectorSource,
        style: VectorStyle,
        /// Labels placed, turned, hidden or reworded by hand, per feature
        /// id (the table's `rowid`). Kept on the layer, not the style, so
        /// replacing the style (a preset, `carto style set`) leaves them
        /// alone. A feature labelled by several label symbol layers gets
        /// the same override for each.
        #[serde(
            default,
            skip_serializing_if = "BTreeMap::is_empty",
            with = "feature_keys"
        )]
        #[schemars(with = "BTreeMap<i64, LabelOverride>")]
        label_overrides: BTreeMap<i64, LabelOverride>,
    },
    Raster {
        source: RasterSource,
        /// Projects written before raster styles read with the default.
        #[serde(default)]
        style: RasterStyle,
    },
    Terrain {
        document: TerrainDocument,
    },
    Group {
        children: Vec<Layer>,
    },
}

/// A hand edit of one feature's label (PLAN §3.3): it keeps the data live,
/// so the text still comes from the style unless `text` replaces it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct LabelOverride {
    /// Where the label's anchor (the centre of its first baseline) goes, in
    /// the layer's CRS (longitude and latitude for a geographic layer), so
    /// that it stays put across zooms and changes of map projection. A
    /// label with a position is placed there whatever else is in the way.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<[f64; 2]>,
    /// Degrees clockwise from horizontal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rotation_deg: Option<f64>,
    /// No label for the feature.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hidden: bool,
    /// Replaces the text the style gives the feature.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

/// Feature-id keys written as JSON object keys. `LayerKind` is read through
/// serde's buffered content (it is flattened into `Layer` and tagged), which
/// hands map keys over as strings, so they are parsed here.
mod feature_keys {
    use std::collections::BTreeMap;

    use serde::de::Error;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    use super::LabelOverride;

    pub fn serialize<S: Serializer>(
        map: &BTreeMap<i64, LabelOverride>,
        s: S,
    ) -> Result<S::Ok, S::Error> {
        map.serialize(s)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        d: D,
    ) -> Result<BTreeMap<i64, LabelOverride>, D::Error> {
        BTreeMap::<String, LabelOverride>::deserialize(d)?
            .into_iter()
            .map(|(k, v)| {
                k.parse()
                    .map(|k| (k, v))
                    .map_err(|_| D::Error::custom(format!("feature id “{k}” is not an integer")))
            })
            .collect()
    }
}

impl LabelOverride {
    /// Whether it changes nothing: every field is its default.
    pub fn is_empty(&self) -> bool {
        *self == LabelOverride::default()
    }
}

impl LayerKind {
    /// A vector layer's label overrides; `None` for other layers.
    pub fn label_overrides(&self) -> Option<&BTreeMap<i64, LabelOverride>> {
        match self {
            LayerKind::Vector {
                label_overrides, ..
            } => Some(label_overrides),
            _ => None,
        }
    }

    pub fn type_name(&self) -> &'static str {
        match self {
            LayerKind::Vector { .. } => "vector",
            LayerKind::Raster { .. } => "raster",
            LayerKind::Terrain { .. } => "terrain",
            LayerKind::Group { .. } => "group",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum VectorSource {
    /// A table in the project database.
    Table {
        table: String,
        geometry_column: String,
        crs: Crs,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        derived: Option<Box<crate::derived_terrain::DerivedTerrainVector>>,
    },
    /// Vector tiles cached in the project database in Web Mercator.
    Tiles {
        url: TileUrl,
        source_layer: String,
        min_zoom: u8,
        max_zoom: u8,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        attribution: Option<String>,
        table: String,
    },
    /// A file read on demand through GDAL (not imported). Not drawn yet:
    /// a render leaves the layer empty and warns, naming it.
    //
    // Nothing in the engine creates such a layer (imports always make a
    // `Table`), so rather than reject a project that has one at load, the
    // renderer warns (#218). Drawing it means reading it through DuckDB's
    // `ST_Read` on each render, with the same window, clip and style path
    // as a table.
    File {
        path: PathBuf,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        layer: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        crs: Option<Crs>,
    },
}

pub use crate::raster_source::{OgcServiceLink, RasterSource};
/// Where an on-demand vector tile set is read. Tile cache tables are
/// shared by source, while each map layer selects one named source layer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "kind", content = "url", rename_all = "snake_case")]
pub enum TileUrl {
    Xyz(String),
    /// A local PMTiles archive or an HTTP(S) archive read by byte ranges.
    Pmtiles(String),
}

impl TileUrl {
    pub fn validate(&self) -> Result<(), String> {
        match self {
            Self::Pmtiles(path) => {
                if path.trim().is_empty() || path.chars().any(char::is_control) {
                    return Err("PMTiles needs a local path or HTTP(S) URL".into());
                }
                if path.contains("://")
                    && !(path.starts_with("https://") || path.starts_with("http://"))
                {
                    return Err("PMTiles URLs must use http:// or https://".into());
                }
                Ok(())
            }
            Self::Xyz(url) => {
                if !(url.starts_with("https://") || url.starts_with("http://")) {
                    return Err("vector tile URL must use http:// or https://".into());
                }
                if !url.contains("{z}")
                    || !url.contains("{x}")
                    || !(url.contains("{y}") || url.contains("{-y}"))
                {
                    return Err(
                        "vector tile URL needs {z}, {x}, and {y} (or {-y}) placeholders".into(),
                    );
                }
                let rest = ["{z}", "{x}", "{y}", "{-y}", "{s}"]
                    .iter()
                    .fold(url.clone(), |s, key| s.replace(key, ""));
                if rest.contains(['{', '}']) || url.chars().any(char::is_control) {
                    return Err(
                        "vector tile URL has an unsupported placeholder or control character"
                            .into(),
                    );
                }
                // The engine's HTTP client refuses user information (#336:
                // credentials are opaque references, never part of a URL),
                // so such a layer would draw nothing; refuse it here, with
                // the remedy, rather than on every canvas frame. Read from
                // the text: `{s}` in a host is not a URL `url::Url` parses.
                let authority = url
                    .split_once("://")
                    .map_or("", |(_, rest)| rest)
                    .split(['/', '?', '#'])
                    .next()
                    .unwrap_or("");
                if authority.contains('@') {
                    return Err(
                        "vector tile URL must not carry user information: credentials \
                         are opaque references, never part of a URL; remove the user \
                         name and password before the host"
                            .into(),
                    );
                }
                Ok(())
            }
        }
    }

    /// FNV-1a, deliberately fixed across processes and Rust versions. The
    /// reserved prefix prevents imported user tables from replacing caches.
    pub fn table_name(&self) -> String {
        let (Self::Xyz(url) | Self::Pmtiles(url)) = self;
        let hash = url.as_bytes().iter().fold(0x811c9dc5u32, |hash, byte| {
            (hash ^ u32::from(*byte)).wrapping_mul(0x01000193)
        });
        format!("__carto_tiles_{hash:08x}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Project {
        let mut p = Project::new("Test");
        p.layers.push(Layer::vector(
            "Countries",
            VectorSource::Table {
                table: "countries".into(),
                geometry_column: "geom".into(),
                crs: Crs::WGS84,
                derived: None,
            },
            VectorStyle::default_polygon(),
        ));
        p.layers.push(Layer::group(
            "Terrain",
            vec![Layer::new(
                "Relief",
                LayerKind::Terrain {
                    document: TerrainDocument::from_legacy(
                        RasterSource::File {
                            path: "dem.tif".into(),
                            managed: None,
                        },
                        LegacyTerrainPipeline::classic(),
                    ),
                },
            )],
        ));
        p
    }

    #[test]
    fn vector_tile_sources_validate_and_round_trip() {
        let url = TileUrl::Xyz("https://tiles.example/{z}/{x}/{y}.pbf".into());
        url.validate().unwrap();
        assert_eq!(url.table_name(), "__carto_tiles_feafaf67");
        let source = VectorSource::Tiles {
            url,
            source_layer: "water".into(),
            min_zoom: 0,
            max_zoom: 14,
            attribution: Some("Test contributors".into()),
            table: "__carto_tiles_feafaf67".into(),
        };
        let json = serde_json::to_string(&source).unwrap();
        assert_eq!(serde_json::from_str::<VectorSource>(&json).unwrap(), source);
        for invalid in [
            "file:///{z}/{x}/{y}",
            "https://tiles.example/planet",
            "https://tiles.example/{z}/{x}/{t}",
            "https://tiles.example/{z}/{x}/{y}\n",
            "https://user:hunter2@tiles.example/{z}/{x}/{y}.pbf",
            "https://key@{s}.tiles.example/{z}/{x}/{y}.pbf",
        ] {
            assert!(
                TileUrl::Xyz(invalid.into()).validate().is_err(),
                "{invalid:?}"
            );
        }
        let refused = TileUrl::Xyz("https://user:hunter2@tiles.example/{z}/{x}/{y}.pbf".into())
            .validate()
            .unwrap_err();
        assert!(
            refused.contains("user information") && refused.contains("credentials"),
            "{refused}"
        );
        assert!(!refused.contains("hunter2"), "{refused}");
        TileUrl::Xyz("https://{s}.tiles.example/{z}/{x}/{-y}.pbf".into())
            .validate()
            .unwrap();
        // An `@` past the host is a path or query, not user information.
        TileUrl::Xyz("https://tiles.example/@v2/{z}/{x}/{y}.pbf?by=a@b".into())
            .validate()
            .unwrap();
    }

    #[test]
    fn pmtiles_vector_sources_keep_local_paths_and_remote_urls() {
        for path in [
            "/tmp/My Map.pmtiles",
            "https://tiles.example/map.pmtiles?version=1",
        ] {
            let url = TileUrl::Pmtiles(path.into());
            url.validate().unwrap();
            let json = serde_json::to_string(&url).unwrap();
            assert!(json.contains("pmtiles"));
            assert_eq!(serde_json::from_str::<TileUrl>(&json).unwrap(), url);
            assert!(url.table_name().starts_with("__carto_tiles_"));
        }
        for path in ["", " ", "ftp://example/map.pmtiles", "/tmp/map\n.pmtiles"] {
            assert!(TileUrl::Pmtiles(path.into()).validate().is_err());
        }
    }

    #[test]
    fn json_round_trip() {
        let p = sample();
        let json = p.to_json().unwrap();
        let back = Project::from_json(&json).unwrap();
        assert_eq!(p, back);
        assert!(json.contains(r#""type": "vector""#));
        assert!(json.contains(r#""kind": "table""#));
    }

    /// A raster layer written before raster styles (#212) reads with the
    /// default style, and a styled one round-trips.
    #[test]
    fn raster_layers_read_without_a_style() {
        let json = r#"{"id": "6a1f0f0e-8d3b-4c55-9a51-2b7f1e0c9d41", "name": "dem",
            "type": "raster", "source": {"path": "dem.tif"}}"#;
        let layer: Layer = serde_json::from_str(json).unwrap();
        let LayerKind::Raster { source, style } = &layer.kind else {
            panic!("{layer:?}");
        };
        assert_eq!(source.file_path(), Some(std::path::Path::new("dem.tif")));
        assert_eq!(*style, RasterStyle::default());
        let styled = Layer::raster(
            "rgb",
            RasterSource::File {
                path: "rgb.tif".into(),
                managed: None,
            },
            RasterStyle::default_for(4, Some(4)),
        );
        let back: Layer = serde_json::from_str(&serde_json::to_string(&styled).unwrap()).unwrap();
        assert_eq!(back, styled);
    }

    /// A layer from before #57 has no source record and loads with none; a
    /// catalog layer's record round-trips beside the vector source it adds,
    /// under its own key.
    #[test]
    fn a_layer_without_a_source_loads_and_a_catalog_source_round_trips() {
        // As a package before #57 wrote it: no `provenance` key.
        let json = serde_json::to_value(&sample().layers[0]).unwrap();
        assert!(json.get("provenance").is_none());
        let mut layer: Layer = serde_json::from_value(json).unwrap();
        assert_eq!(layer.source, None);
        assert!(
            !serde_json::to_string(&layer)
                .unwrap()
                .contains("provenance")
        );
        let snapshot =
            serde_json::json!({"dataset_id": "fixture.places", "retrieved_on": "2026-10-20"});
        layer.source = Some(crate::LayerSource::Catalog {
            snapshot: snapshot.clone(),
        });
        let value = serde_json::to_value(&layer).unwrap();
        assert_eq!(value["provenance"]["kind"], "catalog");
        assert_eq!(value["provenance"]["snapshot"], snapshot);
        assert_eq!(value["source"]["kind"], "table", "the data source is kept");
        let back: Layer = serde_json::from_value(value).unwrap();
        assert_eq!(back, layer);
        assert!(matches!(back.kind, LayerKind::Vector { .. }));
    }

    #[test]
    fn find_nested_layer() {
        let p = sample();
        let relief_id = match &p.layers[1].kind {
            LayerKind::Group { children } => children[0].id,
            _ => unreachable!(),
        };
        assert_eq!(p.layer(relief_id).unwrap().name, "Relief");
        assert_eq!(p.layer_index(relief_id), None);
        assert_eq!(p.layer_index(p.layers[0].id), Some(0));
    }

    /// Projects written before layers had a blend mode, lock or scale range
    /// read with the defaults, and the defaults are not written, so schema 1
    /// files keep their shape.
    #[test]
    fn layer_tree_properties_default_and_round_trip() {
        let mut p = sample();
        let json = p.to_json().unwrap();
        for key in [
            "blend",
            "locked",
            "assistant_protected",
            "min_scale",
            "max_scale",
        ] {
            assert!(!json.contains(key), "{key} is not written by default");
        }
        let countries = &mut p.layers[0];
        countries.blend = BlendMode::Multiply;
        countries.locked = true;
        countries.assistant_protected = true;
        countries.min_scale = Some(1e6);
        countries.max_scale = Some(5e7);
        let json = p.to_json().unwrap();
        assert!(json.contains(r#""blend": "multiply""#), "{json}");
        assert!(json.contains(r#""locked": true"#));
        assert!(json.contains(r#""assistant_protected": true"#));
        assert!(json.contains(r#""min_scale": 1000000.0"#));
        let back = Project::from_json(&json).unwrap();
        assert_eq!(back, p);
        assert_eq!(back.schema_version, BASE_SCHEMA_VERSION);
        assert_eq!(BASE_SCHEMA_VERSION, 6);
    }

    /// Label overrides round-trip with only the fields set; a project
    /// written before them reads with none and writes none, preserving its
    /// non-terrain shape during migration.
    #[test]
    fn label_overrides_default_and_round_trip() {
        let mut p = sample();
        let json = p.to_json().unwrap();
        assert!(!json.contains("label_overrides"), "{json}");
        let back = Project::from_json(&json).unwrap();
        assert_eq!(
            back.layers[0].kind.label_overrides(),
            Some(&BTreeMap::new())
        );
        assert_eq!(back.layers[1].kind.label_overrides(), None);

        let LayerKind::Vector {
            label_overrides, ..
        } = &mut p.layers[0].kind
        else {
            unreachable!()
        };
        label_overrides.insert(
            42,
            LabelOverride {
                position: Some([-5.0, 45.5]),
                ..Default::default()
            },
        );
        label_overrides.insert(
            7,
            LabelOverride {
                rotation_deg: Some(30.0),
                hidden: true,
                text: Some("Gaul".into()),
                ..Default::default()
            },
        );
        let json = p.to_json().unwrap();
        assert!(json.contains(r#""label_overrides""#), "{json}");
        assert!(json.contains(r#""42": {"#), "keyed by feature id: {json}");
        assert!(json.contains(r#""position": ["#));
        assert!(
            !json.contains(r#""hidden": false"#),
            "defaults are not written"
        );
        let back = Project::from_json(&json).unwrap();
        assert_eq!(back, p);
        assert_eq!(back.schema_version, BASE_SCHEMA_VERSION);
        let ids: Vec<i64> = back.layers[0]
            .kind
            .label_overrides()
            .unwrap()
            .keys()
            .copied()
            .collect();
        assert_eq!(ids, [7, 42], "in feature-id order");
        assert!(LabelOverride::default().is_empty());
        let hidden = LabelOverride {
            hidden: true,
            ..Default::default()
        };
        assert!(!hidden.is_empty());
    }

    #[test]
    fn scale_range_is_inclusive_and_open_ended() {
        let mut l = Layer::group("G", Vec::new());
        assert!(l.shows_at_scale(1.0) && l.shows_at_scale(1e12));
        l.min_scale = Some(1e6);
        assert!(!l.shows_at_scale(999_999.0));
        assert!(l.shows_at_scale(1e6) && l.shows_at_scale(1e12));
        l.max_scale = Some(5e7);
        assert!(l.shows_at_scale(5e7));
        assert!(!l.shows_at_scale(5.1e7));
        l.min_scale = None;
        assert!(l.shows_at_scale(1.0));
    }

    #[test]
    fn locate_detach_and_attach_at_any_depth() {
        let mut p = sample();
        let countries = p.layers[0].id;
        let terrain = p.layers[1].id;
        let relief = p.layers[1].children().unwrap()[0].id;
        assert_eq!(p.locate(countries), Some((None, 0)));
        assert_eq!(p.locate(relief), Some((Some(terrain), 0)));
        assert_eq!(p.locate(LayerId::new()), None);
        assert_eq!(
            p.lineage(relief).iter().map(|l| l.id).collect::<Vec<_>>(),
            [relief, terrain]
        );
        assert!(p.lineage(LayerId::new()).is_empty());

        let layer = p.detach(relief).unwrap();
        assert!(p.layers[1].children().unwrap().is_empty());
        assert_eq!(p.locate(relief), None);
        // Not into a vector layer, nor a missing one; the layer comes back.
        let layer = *p.attach(Some(countries), 0, layer).unwrap_err();
        let layer = *p.attach(Some(LayerId::new()), 0, layer).unwrap_err();
        p.attach(None, 99, layer).unwrap();
        assert_eq!(p.locate(relief), Some((None, 2)));
        let layer = p.detach(relief).unwrap();
        p.attach(Some(terrain), 0, layer).unwrap();
        assert_eq!(p, sample_with_ids(&p));
        assert!(p.children_of(Some(countries)).is_none());
        assert_eq!(p.children_of(None).unwrap().len(), 2);
    }

    /// `sample()` with the ids of `like`, for comparing whole trees.
    fn sample_with_ids(like: &Project) -> Project {
        let mut p = sample();
        p.document_id = like.document_id;
        p.layers[0].id = like.layers[0].id;
        p.layers[1].id = like.layers[1].id;
        let relief = like.layers[1].children().unwrap()[0].id;
        p.layers[1].children_mut().unwrap()[0].id = relief;
        p
    }

    #[test]
    fn a_locked_group_locks_what_is_in_it() {
        let mut p = sample();
        let terrain = p.layers[1].id;
        let relief = p.layers[1].children().unwrap()[0].id;
        assert!(p.lock_holder(relief).is_none());
        p.layer_mut(terrain).unwrap().locked = true;
        assert_eq!(p.lock_holder(relief).unwrap().id, terrain);
        p.layer_mut(relief).unwrap().locked = true;
        assert_eq!(p.lock_holder(relief).unwrap().id, relief);
        assert!(p.lock_holder(p.layers[0].id).is_none());
    }

    #[test]
    fn assistant_protection_holder_is_the_layer_or_its_innermost_protected_group() {
        let mut p = sample();
        let terrain = p.layers[1].id;
        let relief = p.layers[1].children().unwrap()[0].id;
        assert!(p.assistant_protection_holder(relief).is_none());
        p.layer_mut(terrain).unwrap().assistant_protected = true;
        assert_eq!(p.assistant_protection_holder(relief).unwrap().id, terrain);
        // Protection is not a lock.
        assert!(p.lock_holder(relief).is_none());
        p.layer_mut(relief).unwrap().assistant_protected = true;
        assert_eq!(p.assistant_protection_holder(relief).unwrap().id, relief);
        assert!(p.assistant_protection_holder(p.layers[0].id).is_none());
    }

    /// `sample()` as a schema 5 file: no pages.
    fn v5_json() -> serde_json::Value {
        let mut v = serde_json::to_value(sample()).unwrap();
        v["schema_version"] = 5.into();
        v.as_object_mut().unwrap().remove("pages");
        v
    }

    /// `sample()` as a schema 4 file: no identity, revision or pages.
    fn v4_json() -> serde_json::Value {
        let mut v = v5_json();
        v["schema_version"] = 4.into();
        let object = v.as_object_mut().unwrap();
        object.remove("document_id");
        object.remove("revision");
        v
    }

    #[test]
    fn schema_4_loads_with_a_fresh_identity_and_saves_as_current() {
        let text = v4_json().to_string();
        let a = Project::from_json(&text).unwrap();
        let b = Project::from_json(&text).unwrap();
        assert_eq!(a.schema_version, BASE_SCHEMA_VERSION);
        assert_eq!((a.revision, a.parent_document_id), (0, None));
        assert_ne!(a.document_id, b.document_id, "assigned on load");
        assert!(a.pages.is_empty());
        let saved: serde_json::Value = serde_json::to_value(&a).unwrap();
        assert_eq!(saved["schema_version"], 6);
        assert_eq!(saved["document_id"], a.document_id.to_string());
        assert_eq!(saved["revision"], 0);
        assert!(
            saved.get("parent_document_id").is_none(),
            "not written when none"
        );
        let back = Project::from_json(&saved.to_string()).unwrap();
        assert_eq!(back, a, "the assigned id is kept once saved");
    }

    #[test]
    fn schema_5_round_trips_identity_and_revision() {
        let mut p = sample();
        p.revision = 42;
        p.parent_document_id = Some(DocumentId::new());
        let back = Project::from_json(&p.to_json().unwrap()).unwrap();
        assert_eq!(back, p);
        assert_eq!(
            back.document_id.to_string().parse::<DocumentId>().unwrap(),
            p.document_id
        );
    }

    #[test]
    fn identity_is_refused_before_5_and_required_in_5() {
        for key in ["document_id", "parent_document_id", "revision"] {
            let mut v = v4_json();
            v[key] = match key {
                "revision" => 3.into(),
                _ => DocumentId::new().to_string().into(),
            };
            let error = Project::from_json(&v.to_string()).unwrap_err().to_string();
            assert!(error.contains("before 5"), "{key}: {error}");
        }
        for key in ["document_id", "revision"] {
            let mut v = serde_json::to_value(sample()).unwrap();
            v.as_object_mut().unwrap().remove(key);
            let error = Project::from_json(&v.to_string()).unwrap_err().to_string();
            assert!(error.contains(key), "{key}: {error}");
        }
        let mut v = serde_json::to_value(sample()).unwrap();
        v["document_id"] = "not-a-uuid".into();
        assert!(Project::from_json(&v.to_string()).is_err());
    }

    /// Schema 6 (#837): a schema 5 file reads with no pages, keeps its
    /// identity and revision, and is written back as 6 with `pages` last;
    /// nothing else of it changes.
    #[test]
    fn schema_5_loads_without_pages_and_saves_as_6() {
        let mut v5 = v5_json();
        v5["revision"] = 7.into();
        let p = Project::from_json(&v5.to_string()).unwrap();
        assert_eq!(BASE_SCHEMA_VERSION, 6);
        assert_eq!(p.schema_version, 6);
        assert_eq!((p.document_id, p.revision), (sample_id(&v5), 7));
        assert!(p.pages.is_empty());
        let saved = serde_json::to_value(&p).unwrap();
        let keys: Vec<&str> = saved
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(keys.last(), Some(&"pages"));
        assert_eq!(saved["pages"], serde_json::json!([]));
        let mut expected = v5.clone();
        expected["schema_version"] = 6.into();
        expected["pages"] = serde_json::json!([]);
        assert_eq!(saved, expected, "only the version and pages differ");
    }

    fn sample_id(v: &serde_json::Value) -> DocumentId {
        v["document_id"].as_str().unwrap().parse().unwrap()
    }

    #[test]
    fn pages_are_refused_before_6_and_validated_in_6() {
        for version in [1, 4, 5] {
            let mut v = if version == 5 { v5_json() } else { v4_json() };
            v["schema_version"] = version.into();
            if version == 1 {
                v.as_object_mut().unwrap().remove("terrain_presets");
            }
            v["pages"] = serde_json::json!([]);
            let error = Project::from_json(&v.to_string()).unwrap_err().to_string();
            assert!(
                error.contains("before 6 cannot contain pages"),
                "{version}: {error}"
            );
        }
        let mut p = sample();
        let mut page = crate::art::Page::new("Sheet", [595.0, 842.0]);
        page.items.push(crate::art::ArtNode::new(
            "Box",
            crate::art::ArtKind::Rect {
                w: 10.0,
                h: 10.0,
                corner: 1.0,
            },
        ));
        p.pages.push(page);
        let back = Project::from_json(&p.to_json().unwrap()).unwrap();
        assert_eq!(back, p);
        // An invalid page fails to read, and fails to write.
        let mut v = serde_json::to_value(&p).unwrap();
        v["pages"][0]["size_pt"] = serde_json::json!([0.0, 842.0]);
        assert!(Project::from_json(&v.to_string()).is_err());
        p.pages[0].bleed_pt = -1.0;
        assert!(p.to_json().is_err());
        // An artwork kind this build does not know fails to read.
        let mut v = serde_json::to_value(&back).unwrap();
        v["pages"][0]["items"][0]["kind"] = serde_json::json!({"type": "hexagon", "r": 2});
        assert!(Project::from_json(&v.to_string()).is_err());
    }
    #[test]
    fn nested_artwork_edge_effects_choose_a_reader_without_upgrading_legacy_blur() {
        use crate::art::{
            Appearance, ArtKind, ArtNode, Effect, EffectKind, Page, effects::EdgeLight,
        };
        use crate::color::ColorValue;
        use crate::command::{AddPage, History, RemoveArt, SetArtAppearance};
        use crate::style::Color;

        let validator = jsonschema::validator_for(&crate::schema::project().to_value()).unwrap();
        let verify = |project: &Project, expected| {
            assert_eq!(project.schema_version, expected);
            let mut json = serde_json::to_value(project).unwrap();
            assert!(
                validator.is_valid(&json),
                "generated schema rejected v{expected} artwork"
            );
            assert_eq!(&Project::from_json(&json.to_string()).unwrap(), project);
            json["schema_version"] = if expected == 11 { 6 } else { 11 }.into();
            assert!(!validator.is_valid(&json));
            assert!(Project::from_json(&json.to_string()).is_err());
        };
        let mut p = Project::new("Artwork");
        let mut history = History::new();
        let mut shore = ArtNode::new(
            "Shore",
            ArtKind::Rect {
                w: 100.,
                h: 50.,
                corner: 0.,
            },
        );
        let id = shore.id;
        let blur = Appearance::none().with_effects(vec![Effect::new(EffectKind::blur(3.))]);
        shore.appearance = blur.clone();
        let group = ArtNode::new(
            "Atlas",
            ArtKind::Group {
                children: vec![shore],
                clip: None,
                mask: None,
            },
        );
        let mut page = Page::new("Coast", [200., 200.]);
        page.items.push(group);
        history
            .execute(&mut p, Box::new(AddPage { page, index: None }))
            .unwrap();
        verify(&p, 6);
        let glow = Effect::new(EffectKind::InnerGlow(EdgeLight {
            size_pt: 4.,
            choke: 0.5,
            opacity: 0.7,
            color: ColorValue::rgb(Color::BLACK),
            blend: Default::default(),
        }))
        .with_enabled(false);
        let next = blur.clone().with_effects(vec![glow]);
        history
            .execute(&mut p, Box::new(SetArtAppearance::new(id, blur, next)))
            .unwrap();
        verify(&p, 11);
        history.undo(&mut p).unwrap();
        verify(&p, 6);
        history.redo(&mut p).unwrap();
        verify(&p, 11);
        history
            .execute(&mut p, Box::new(RemoveArt::new(id)))
            .unwrap();
        verify(&p, 6);
        history.undo(&mut p).unwrap();
        verify(&p, 11);

        let gradient = serde_json::from_value(serde_json::json!({
            "type":"gradient","shape":"linear","units":"object","start":[0,0],"end":[1,1],
            "stops":[{"offset":0,"color":"#171717"},{"offset":1,"color":"#eeeeee"}]
        }))
        .unwrap();
        let before = p.art(id).unwrap().appearance.clone();
        let after = before
            .clone()
            .with_fill(Some(crate::art::Paint::from_surface(gradient)));
        history
            .execute(&mut p, Box::new(SetArtAppearance::new(id, before, after)))
            .unwrap();
        verify(&p, 13);
        history.undo(&mut p).unwrap();
        verify(&p, 11);
        history.redo(&mut p).unwrap();
        verify(&p, 13);
    }

    #[test]
    fn nested_layer_effects_choose_the_minimum_reader_through_undo_and_capture() {
        use crate::art::{Effect, EffectKind};
        use crate::command::{History, SetLayerEffects};
        let validator = jsonschema::validator_for(&crate::schema::project().to_value()).unwrap();
        let mut project = Project::new("Atlas");
        let coast = Layer::group("Coast", vec![]);
        let id = coast.id;
        let atlas = Layer::group("Atlas", vec![coast]);
        let atlas_id = atlas.id;
        project.replace_layers(vec![atlas]);
        let check = |p: &Project, expected: u32| {
            let mut json = serde_json::to_value(p).unwrap();
            assert_eq!(p.schema_version, expected);
            assert!(validator.is_valid(&json));
            assert_eq!(&Project::from_json(&p.to_json().unwrap()).unwrap(), p);
            for wrong in [6, 7, 8, 9, 10, 11].into_iter().filter(|v| *v != expected) {
                json["schema_version"] = wrong.into();
                assert!(
                    !validator.is_valid(&json),
                    "schema accepted version {wrong}"
                );
                assert!(
                    Project::from_json(&json.to_string()).is_err(),
                    "reader accepted {wrong}"
                );
            }
        };
        check(&project, 6);
        let settings = VisibilitySettings::montana_atlas(project.document_id);
        project.set_visibility(Some(settings.clone()));
        check(&project, 7);
        let mut history = History::new();
        let off = Effect::new(EffectKind::blur(3.0)).with_enabled(false);
        history
            .execute(&mut project, Box::new(SetLayerEffects::new(id, vec![off])))
            .unwrap();
        check(&project, 11);
        history.undo(&mut project).unwrap();
        check(&project, 7);
        history.redo(&mut project).unwrap();
        project.set_visibility(None);
        check(&project, 11);
        let group = project.detach(atlas_id).unwrap();
        check(&project, 6);
        project.attach(None, 0, group).unwrap();
        check(&project, 11);
        project.set_visibility(Some(settings.clone()));
        project.replace_layers(vec![]);
        check(&project, 7);

        let mut terrain = Layer::group("Surface", vec![]);
        let surface_id = terrain.id;
        terrain.source = Some(crate::LayerSource::TerrainSurfaceV1 {
            recipe: crate::layer_source::TerrainSurfaceRecipe {
                source_layer: LayerId::new(),
                azimuth_deg: 315.,
                altitude_deg: 45.,
                z_factor: 1.,
                fill_small_voids: false,
                contour_interval_m: 100.,
            },
        });
        let atlas = Layer::group("Relief", vec![terrain]);
        project.attach(None, 0, atlas).unwrap();
        check(&project, 8);
        project.set_visibility(None);
        check(&project, 8);
        project.set_visibility(Some(settings));
        let off = Effect::new(EffectKind::blur(2.)).with_enabled(false);
        history
            .execute(
                &mut project,
                Box::new(SetLayerEffects::new(surface_id, vec![off])),
            )
            .unwrap();
        check(&project, 11);
        history.undo(&mut project).unwrap();
        check(&project, 8);
        history.redo(&mut project).unwrap();
        check(&project, 11);
        let surface = project.detach(surface_id).unwrap();
        check(&project, 7);
        project.attach(None, 0, surface).unwrap();
        check(&project, 11);
        project.set_measurement_policy(Some(crate::measurement::MeasurementPolicy::default()));
        check(&project, 11);
        let surface = project.detach(surface_id).unwrap();
        check(&project, 9);
        project.attach(None, 0, surface).unwrap();
        check(&project, 11);
    }
}
