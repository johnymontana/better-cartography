//! The data catalog through the FFI (#51, ADR 0014): search, describe and
//! plan over the bundled descriptors, as JSON text like
//! `describe_capability`. Swift (#52) decodes the replies with Codable types
//! mirroring `schemas/catalog.schema.json`, so no UniFFI record mirrors them.
//! All three are offline inspections: nothing is sent and nothing commits.

use carto_session::{CatalogSearchRequest, PlanRequest, SessionError};

use crate::{Engine, EngineError};

fn invalid(what: &str, e: serde_json::Error) -> EngineError {
    EngineError::Failed(format!("{what}: {e}"))
}

fn encoded(result: serde_json::Result<String>) -> Result<String, EngineError> {
    result.map_err(|e| EngineError::from(SessionError::from(e)))
}

#[uniffi::export]
impl Engine {
    /// A catalog search: `request_json` is a `CatalogSearchRequest`
    /// (`{"text": …, "area": {"kind": "map_extent"} | null, "limit": 20,
    /// "offset": 0}`), the reply a `SearchPage`.
    pub fn catalog_search(&self, request_json: String) -> Result<String, EngineError> {
        let request: CatalogSearchRequest = serde_json::from_str(&request_json)
            .map_err(|e| invalid("catalog search request", e))?;
        let page = self.with(|s| s.catalog_search(request))?;
        encoded(serde_json::to_string(&page))
    }

    /// One bundled `DatasetDescriptor` as JSON; fails for an unknown id.
    pub fn catalog_describe(&self, dataset_id: String) -> Result<String, EngineError> {
        let descriptor = self.with(|s| s.catalog_describe(&dataset_id))?;
        encoded(serde_json::to_string(&descriptor))
    }

    /// An `AcquisitionPlan` for `request_json`, a `PlanRequest`
    /// (`{"dataset_id": …, "area": {"kind": "current_view", "extent": …}}`);
    /// the area is frozen at the document's current revision.
    pub fn catalog_plan(&self, request_json: String) -> Result<String, EngineError> {
        let request: PlanRequest =
            serde_json::from_str(&request_json).map_err(|e| invalid("catalog plan request", e))?;
        let plan = self.with(|s| s.catalog_plan(request))?;
        encoded(serde_json::to_string(&plan))
    }
}

#[cfg(test)]
mod tests {
    use carto_session::{AcquisitionPlan, CatalogSearchPage, DatasetDescriptor};
    use serde_json::json;

    use crate::Engine;

    #[test]
    fn catalog_ffi_round_trips_engine_json() {
        let engine = Engine::new();
        let page: CatalogSearchPage = serde_json::from_str(
            &engine
                .catalog_search(json!({"text":"buildings"}).to_string())
                .unwrap(),
        )
        .unwrap();
        assert_eq!(page.hits[0].dataset_id, "overture.buildings");
        let descriptor: DatasetDescriptor =
            serde_json::from_str(&engine.catalog_describe("overture.places".into()).unwrap())
                .unwrap();
        assert_eq!(descriptor.id, "overture.places");
        assert!(engine.catalog_describe("nope.none".into()).is_err());
        let reply = engine
            .catalog_plan(
                json!({"dataset_id":"overture.land_cover","area":{"kind":"map_extent"}})
                    .to_string(),
            )
            .unwrap();
        let plan: AcquisitionPlan = serde_json::from_str(&reply).unwrap();
        assert!(!plan.acquirable);
        assert_eq!(plan.area.crs, "EPSG:4326");
        // The reply is the engine's JSON exactly: what the CLI's --json and
        // the assistant's catalog.acquisition.preview print (CAT-07).
        let direct = engine
            .with(|s| {
                s.catalog_plan(carto_session::PlanRequest {
                    dataset_id: "overture.land_cover".into(),
                    area: carto_session::AreaKind::MapExtent,
                    clip: true,
                    layer_name: None,
                    credential: Default::default(),
                })
            })
            .unwrap();
        assert_eq!(reply, serde_json::to_string(&direct).unwrap());
        assert!(engine.catalog_plan("{".into()).is_err());
        assert!(
            engine
                .catalog_search(json!({"secret":"k"}).to_string())
                .is_err()
        );
    }
}
