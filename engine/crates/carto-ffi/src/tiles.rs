//! Thin tile-layer construction records; fetching and styling live in the engine.
use crate::{Engine, EngineError, LayerSummary};

#[derive(Debug, Clone, PartialEq, uniffi::Enum)]
pub enum TileUrlSpec {
    Xyz { url: String },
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
        let TileUrlSpec::Xyz { url } = spec.url;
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
