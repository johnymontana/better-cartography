#![recursion_limit = "256"]
//! Core domain model for Better Cartography.
//!
//! This crate holds plain data (project, layers, styles, terrain pipelines,
//! the display-list IR) and the command/undo system that mutates it. It has
//! no dependency on DuckDB, GDAL or Skia and does no I/O beyond reading and
//! writing the `.bcarto` package on disk.

pub mod art;
pub mod assets;
pub mod catalog_library;
pub mod color;
pub mod color_profile;
pub mod command;
pub mod coverage;
pub mod derived;
pub mod derived_terrain;
pub mod display_list;
pub mod editable;
pub mod eval;
pub mod feature_override;
pub mod geo;
pub mod layer_source;
pub mod library;
pub mod measurement;
pub mod package;
pub mod print_preset;
pub mod project;
pub mod published;
pub mod raster_preparation;
pub mod raster_sampling;
pub mod raster_source;
pub mod raster_style;
pub mod scene;
pub mod scene_appearance;
pub mod scene_feature;
pub mod scene_mesh;
pub mod scene_profile;
pub mod scene_view;
pub mod schema;
pub mod style;
pub mod terrain;
pub mod thematic;
pub mod visibility;

pub use art::{Appearance, ArtId, ArtKind, ArtNode, Guide, GuideAxis, Page, PageId, Paint, Stroke};
pub use assets::{Asset, AssetError, Assets};
pub use feature_override::{FeatureOverride, FeatureOverrides};
pub use geo::{Bbox, Crs};
pub use layer_source::{LayerSource, TerrainSurfaceRecipe};
pub use project::{
    BASE_SCHEMA_VERSION, DocumentId, LabelOverride, Layer, LayerId, LayerKind, OgcServiceLink,
    Project, RasterSource, SCHEMA_VERSION, TileUrl, VectorSource, View,
};
pub use raster_style::{BandStyle, Levels, RampSpec, RasterStyle, Resampling};
pub use scene::SceneId;
pub use style::{
    Arrows, Color, Expr, FillSymbol, GradientShape, GradientSpec, HatchSymbol, LabelFont,
    LabelHalo, LabelObstacle, LabelShield, LabelSymbol, LineCap, LineJoin, MarkerPlacement,
    MarkerShape, MarkerSymbol, PatternSymbol, Placement, Rule, SimpleLabel, SimpleStyle, StopSpec,
    StrokeSymbol, StyleError, SvgMarkerSymbol, Symbol, SymbolLayer, VectorStyle,
};
