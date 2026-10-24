//! A vector tile layer's completeness through the FFI (#272): the app reads
//! `Engine.tile_layer_status` as JSON text, as `layer_source` returns a
//! source record, and composes no counts of its own.

use carto_session::SessionError;

use crate::{Engine, EngineError};

#[uniffi::export]
impl Engine {
    /// The `TileLayerStatus` of vector tile layer `layer_id` as JSON:
    /// `layer_id`, `layer_name`, `source`, `view` (the last canvas frame's
    /// tiles: requested, cached, empty, pending, failed; `null` with
    /// `view_reason` before one asked) and `cache` (the table's totals).
    /// Fails for an unknown layer or one that is not a vector tile layer.
    pub fn tile_layer_status(&self, layer_id: String) -> Result<String, EngineError> {
        let status = self.with(|s| s.tile_layer_status(&layer_id))?;
        serde_json::to_string(&status).map_err(|e| EngineError::from(SessionError::from(e)))
    }
}

#[cfg(test)]
mod tests {
    use crate::{Engine, TileUrlSpec, VectorTileSpec};

    /// The FFI returns the session's JSON verbatim, `view` null before a
    /// canvas frame; a non-tile or unknown layer is an error. Nothing is
    /// fetched (the host does not exist).
    #[test]
    fn tile_status_ffi_round_trips_engine_json() {
        let engine = Engine::new();
        let layer = engine
            .add_vector_tile_layer(VectorTileSpec {
                name: "Water".into(),
                url: TileUrlSpec::Xyz {
                    url: "https://tiles.example/{z}/{x}/{y}.pbf?token=secret".into(),
                },
                source_layer: "water".into(),
                min_zoom: 0,
                max_zoom: 14,
                attribution: None,
            })
            .unwrap()
            .id;
        let text = engine.tile_layer_status(layer.clone()).unwrap();
        let direct = engine
            .with(|s| Ok(serde_json::to_string(&s.tile_layer_status(&layer)?).unwrap()))
            .unwrap();
        assert_eq!(text, direct);
        let value: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(value["layer_name"], "Water");
        assert_eq!(value["source"]["kind"], "xyz");
        assert_eq!(
            value["source"]["location"],
            "https://tiles.example/{z}/{x}/{y}.pbf"
        );
        assert_eq!(value["source"]["source_layer"], "water");
        assert_eq!(value["view"], serde_json::Value::Null);
        assert_eq!(value["view_reason"], carto_session::NO_CANVAS_VIEW);
        assert_eq!(
            value["cache"],
            serde_json::json!({"tiles": 0, "empty_tiles": 0, "rows": 0, "pinned_tiles": 0})
        );
        assert!(!text.contains("secret"));
        assert!(
            engine
                .tile_layer_status("00000000-0000-0000-0000-000000000000".into())
                .is_err()
        );
    }
}
