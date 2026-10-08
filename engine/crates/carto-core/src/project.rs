use std::fmt;
use std::path::PathBuf;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::geo::{Bbox, Crs};
use crate::style::VectorStyle;
use crate::terrain::TerrainPipeline;

/// Bumped whenever `project.json` changes shape; `package::load` refuses
/// newer versions and migrates older ones.
pub const SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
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

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Project {
    pub schema_version: u32,
    pub name: String,
    /// Map CRS. Every layer is reprojected into it on the fly.
    pub crs: Crs,
    pub view: View,
    pub layers: Vec<Layer>,
}

impl Project {
    pub fn new(name: impl Into<String>) -> Self {
        Project {
            schema_version: SCHEMA_VERSION,
            name: name.into(),
            crs: Crs::default(),
            view: View::default(),
            layers: Vec::new(),
        }
    }

    pub fn to_json(&self) -> serde_json::Result<String> {
        serde_json::to_string_pretty(self)
    }

    pub fn from_json(json: &str) -> serde_json::Result<Self> {
        serde_json::from_str(json)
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
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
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

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Layer {
    pub id: LayerId,
    pub name: String,
    #[serde(default = "default_true")]
    pub visible: bool,
    #[serde(default = "default_opacity")]
    pub opacity: f32,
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
            kind,
        }
    }

    pub fn vector(name: impl Into<String>, source: VectorSource, style: VectorStyle) -> Self {
        Self::new(name, LayerKind::Vector { source, style })
    }

    pub fn group(name: impl Into<String>, children: Vec<Layer>) -> Self {
        Self::new(name, LayerKind::Group { children })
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

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum LayerKind {
    Vector {
        source: VectorSource,
        style: VectorStyle,
    },
    Raster {
        source: RasterSource,
    },
    Terrain {
        source: RasterSource,
        pipeline: TerrainPipeline,
    },
    Group {
        children: Vec<Layer>,
    },
}

impl LayerKind {
    pub fn type_name(&self) -> &'static str {
        match self {
            LayerKind::Vector { .. } => "vector",
            LayerKind::Raster { .. } => "raster",
            LayerKind::Terrain { .. } => "terrain",
            LayerKind::Group { .. } => "group",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum VectorSource {
    /// A table in the project database.
    Table {
        table: String,
        geometry_column: String,
        crs: Crs,
    },
    /// A file read on demand through GDAL (not imported).
    File {
        path: PathBuf,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        layer: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        crs: Option<Crs>,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RasterSource {
    pub path: PathBuf,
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
            },
            VectorStyle::default_polygon(),
        ));
        p.layers.push(Layer::group(
            "Terrain",
            vec![Layer::new(
                "Relief",
                LayerKind::Terrain {
                    source: RasterSource {
                        path: "dem.tif".into(),
                    },
                    pipeline: TerrainPipeline::classic(),
                },
            )],
        ));
        p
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
}
