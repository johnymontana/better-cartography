use crate::{Engine, EngineError};
#[uniffi::export]
impl Engine {
    /// Offline print-scale and viewpoint comparison. Returns the same
    /// NaturalEarthComparison as the CLI and catalog.natural_earth.get.
    pub fn catalog_natural_earth_compare(
        &self,
        request_json: String,
    ) -> Result<String, EngineError> {
        let request = serde_json::from_str(&request_json)
            .map_err(|_| EngineError::Failed("Invalid Natural Earth comparison request.".into()))?;
        let comparison = self.with(|s| s.catalog_natural_earth_compare(request))?;
        serde_json::to_string(&comparison)
            .map_err(|e| EngineError::from(carto_session::SessionError::from(e)))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;
    #[test]
    fn catalog_ffi_natural_earth_round_trips() {
        let engine = Engine::new();
        let revision = engine.revision();
        let cases: Vec<Value> = serde_json::from_str(include_str!(
            "../../../../testdata/catalog-fixtures/natural-earth/scales.json"
        ))
        .unwrap();
        for case in cases {
            let request = case["request"].clone();
            let reply = engine.catalog_natural_earth_compare(request.to_string());
            if case["refused"] == true {
                assert!(reply.is_err());
                continue;
            }
            let direct = engine
                .with(|s| s.catalog_natural_earth_compare(serde_json::from_value(request).unwrap()))
                .unwrap();
            assert_eq!(reply.unwrap(), serde_json::to_string(&direct).unwrap());
        }
        assert_eq!(revision, engine.revision());
    }
}
