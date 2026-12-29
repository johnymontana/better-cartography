//! A layer's catalog source record through the FFI (#57): the inspector's
//! Source section reads `Engine.layer_source` as JSON text, as
//! `catalog_describe` returns a descriptor; Swift decodes it with Codable
//! types mirroring `SourceSnapshot` and composes no text of its own.

use carto_session::SessionError;

use crate::{Engine, EngineError};

#[uniffi::export]
impl Engine {
    /// The `LayerSourceReport` of layer `layer_id` as JSON (`layer_id`,
    /// `layer_name`, `provider_name`, `attribution_text`, `snapshot`), or
    /// `None` when the layer has no catalog source. Fails for an unknown
    /// layer, or a record this build cannot read.
    pub fn layer_source(&self, layer_id: String) -> Result<Option<String>, EngineError> {
        let report = self.with(|s| s.layer_source(&layer_id))?;
        report
            .map(|r| serde_json::to_string(&r))
            .transpose()
            .map_err(|e| EngineError::from(SessionError::from(e)))
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use crate::Engine;

    #[test]
    fn layer_source_ffi_round_trips_engine_json() {
        use carto_testkit::catalog::server::{FaultServer, Resource};
        let server = FaultServer::start();
        server.set_resource(
            carto_catalog::FIXTURE_ASSET_PATH,
            Resource::new(
                carto_testkit::catalog::fixtures::read("vector/places-v1.geojson"),
                "\"v1\"",
                "application/geo+json",
            ),
        );
        let dir = tempfile::tempdir().unwrap();
        let engine = Engine::new();
        engine.set_crs("EPSG:4326".into()).unwrap();
        let local = dir.path().join("square.geojson");
        std::fs::write(
            &local,
            r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{},
            "geometry":{"type":"Polygon","coordinates":[[[9,49],[11,49],[11,51],[9,51],[9,49]]]}}]}"#,
        )
        .unwrap();
        let local = engine
            .import_vector(local.to_string_lossy().into_owned(), None)
            .unwrap()
            .id;
        engine
            .set_catalog_fixture_base_url(Some(server.base_url()))
            .unwrap();
        let plan = engine
            .catalog_plan(
                json!({"dataset_id":"fixture.places","area":{"kind":"current_view",
                       "extent":{"min_x":10.0,"min_y":50.0,"max_x":10.1,"max_y":50.08}}})
                .to_string(),
            )
            .unwrap();
        let id = engine.clone().catalog_acquisition_run(plan, None).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        let done = loop {
            let record = engine.job_record(id.clone()).unwrap();
            if matches!(
                record.state,
                crate::jobs::JobState::Completed
                    | crate::jobs::JobState::Failed
                    | crate::jobs::JobState::Cancelled
            ) {
                break record;
            }
            assert!(std::time::Instant::now() < deadline, "{record:?}");
            std::thread::sleep(std::time::Duration::from_millis(10));
        };
        assert_eq!(done.state, crate::jobs::JobState::Completed, "{done:?}");
        let result: serde_json::Value =
            serde_json::from_str(done.result_json.as_deref().unwrap()).unwrap();
        let layer = result["layer_id"].as_str().unwrap().to_string();
        let text = engine.layer_source(layer.clone()).unwrap().unwrap();
        let direct = engine
            .with(|s| Ok(serde_json::to_string(&s.layer_source(&layer)?.unwrap()).unwrap()))
            .unwrap();
        assert_eq!(text, direct);
        let value: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(value["snapshot"], result["snapshot"]);
        assert_eq!(value["rights"]["printing"], "allowed");
        assert_eq!(
            value["attribution_text"],
            "Catalog fixture pack (synthetic)"
        );
        // The layer row carries the summary and the credit.
        let row = engine
            .list_layers()
            .into_iter()
            .find(|l| l.id == layer)
            .unwrap();
        let summary = row.source.unwrap();
        assert_eq!(summary.dataset_id, "fixture.places");
        assert_eq!(summary.completeness, "complete");
        assert_eq!(
            row.attribution.as_deref(),
            Some("Catalog fixture pack (synthetic)")
        );
        assert_eq!(engine.layer_source(local).unwrap(), None);
        assert!(
            engine
                .layer_source("00000000-0000-0000-0000-000000000000".into())
                .is_err()
        );
    }
}
