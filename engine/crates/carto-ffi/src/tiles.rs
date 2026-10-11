//! Thin tile-layer construction records; fetching and styling live in the engine.
use crate::{Engine, EngineError, LayerSummary};

#[derive(Debug, Clone, PartialEq, uniffi::Enum)]
pub enum TileUrlSpec {
    Xyz { url: String },
    Pmtiles { path_or_url: String },
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct VectorTileSpec {
    pub name: String,
    pub url: TileUrlSpec,
    pub source_layer: String,
    pub min_zoom: u8,
    pub max_zoom: u8,
    pub attribution: Option<String>,
}

#[uniffi::export]
impl Engine {
    pub fn add_vector_tile_layer(&self, spec: VectorTileSpec) -> Result<LayerSummary, EngineError> {
        if let TileUrlSpec::Pmtiles { path_or_url } = &spec.url {
            return self.add_pmtiles(
                path_or_url.clone(),
                PmtilesSpec {
                    name: spec.name,
                    source_layer: Some(spec.source_layer),
                    all_layers: false,
                    min_zoom: Some(spec.min_zoom),
                    max_zoom: Some(spec.max_zoom),
                    attribution: spec.attribution,
                },
            );
        }
        let TileUrlSpec::Xyz { url } = spec.url else {
            unreachable!()
        };
        self.with(|session| {
            session
                .add_vector_tile_layer(carto_session::VectorTileSpec {
                    name: spec.name,
                    url: carto_session::TileUrl::Xyz(url),
                    source_layer: spec.source_layer,
                    min_zoom: spec.min_zoom,
                    max_zoom: spec.max_zoom,
                    attribution: spec.attribution,
                })
                .map(Into::into)
        })
    }
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct PmtilesSpec {
    pub name: String,
    pub source_layer: Option<String>,
    pub all_layers: bool,
    pub min_zoom: Option<u8>,
    pub max_zoom: Option<u8>,
    pub attribution: Option<String>,
}

#[derive(Debug, Clone, uniffi::Enum)]
pub enum TileTypeSpec {
    Mvt,
    Png,
    Jpeg,
    Webp,
    Avif,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct PmtilesVectorLayerSpec {
    pub id: String,
    pub fields: std::collections::HashMap<String, String>,
    pub min_zoom: Option<u8>,
    pub max_zoom: Option<u8>,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct PmtilesInfoSpec {
    pub tile_type: TileTypeSpec,
    pub min_zoom: u8,
    pub max_zoom: u8,
    pub bounds: crate::ViewExtent,
    /// Longitude, latitude and zoom.
    pub center: Vec<f64>,
    pub metadata_json: String,
    pub vector_layers: Vec<PmtilesVectorLayerSpec>,
    pub attribution: Option<String>,
}

#[uniffi::export]
impl Engine {
    /// Reads metadata without locking the document engine.
    pub fn tiles_info(&self, path_or_url: String) -> Result<PmtilesInfoSpec, EngineError> {
        let info = carto_session::tiles_info(&path_or_url)?;
        Ok(PmtilesInfoSpec {
            tile_type: match info.tile_type {
                carto_session::TileType::Mvt => TileTypeSpec::Mvt,
                carto_session::TileType::Png => TileTypeSpec::Png,
                carto_session::TileType::Jpeg => TileTypeSpec::Jpeg,
                carto_session::TileType::Webp => TileTypeSpec::Webp,
                carto_session::TileType::Avif => TileTypeSpec::Avif,
            },
            min_zoom: info.min_zoom,
            max_zoom: info.max_zoom,
            bounds: info.bounds.into(),
            center: info.center.to_vec(),
            metadata_json: info.metadata.to_string(),
            attribution: info.attribution,
            vector_layers: info
                .vector_layers
                .into_iter()
                .map(|layer| PmtilesVectorLayerSpec {
                    id: layer.id,
                    fields: layer.fields.into_iter().collect(),
                    min_zoom: layer.min_zoom,
                    max_zoom: layer.max_zoom,
                })
                .collect(),
        })
    }

    pub fn add_pmtiles(
        &self,
        path_or_url: String,
        spec: PmtilesSpec,
    ) -> Result<LayerSummary, EngineError> {
        let prepared = carto_session::prepare_pmtiles(&path_or_url)?;
        self.with(|session| {
            session
                .add_prepared_pmtiles(
                    prepared,
                    carto_session::PmtilesSpec {
                        name: spec.name,
                        source_layer: spec.source_layer,
                        all_layers: spec.all_layers,
                        min_zoom: spec.min_zoom,
                        max_zoom: spec.max_zoom,
                        attribution: spec.attribution,
                    },
                )
                .map(Into::into)
        })
    }
}
