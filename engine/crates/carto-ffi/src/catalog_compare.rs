//! Compare up to three catalog datasets (#779) through the FFI, as JSON
//! text like the other catalog calls: an offline inspection that sends
//! nothing, starts no job and commits nothing.

use carto_session::{CompareRequest, SessionError};

use crate::{Engine, EngineError};

#[uniffi::export]
impl Engine {
    /// A `Comparison` for `request_json`, a `CompareRequest`
    /// (`{"dataset_ids": ["copernicus.glo-30", "aws.terrain-tiles"],
    /// "area": {"kind": "map_extent"}}`): every dataset planned for one
    /// area frozen at the document's current revision.
    pub fn catalog_compare(&self, request_json: String) -> Result<String, EngineError> {
        let request: CompareRequest = serde_json::from_str(&request_json)
            .map_err(|e| EngineError::Failed(format!("catalog compare request: {e}")))?;
        let comparison = self.with(|s| s.catalog_compare(request))?;
        serde_json::to_string(&comparison).map_err(|e| EngineError::from(SessionError::from(e)))
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use crate::Engine;

    #[test]
    fn gbopen_ffi_reports_the_shared_refusal_and_credit() {
        let engine = Engine::new();
        let before = engine.revision();
        let request = include_str!("../../../../testdata/boundary-examples/usa-adm1.json");
        let reply = engine.catalog_compare(request.into()).unwrap();
        let direct = engine
            .with(|s| s.catalog_compare(serde_json::from_str(request).unwrap()))
            .unwrap();
        assert_eq!(reply, serde_json::to_string(&direct).unwrap());
        let values: serde_json::Value = serde_json::from_str(&reply).unwrap();
        let entries = &values["entries"];
        assert_eq!(entries[0]["boundary"]["year"], 2018);
        assert_eq!(entries[1]["boundary"]["geometry"], "simplified");
        assert!(
            entries[1]["boundary"]["credit"]
                .as_str()
                .unwrap()
                .contains("geoBoundaries")
        );
        assert_eq!(entries[2]["acquirable"], false);
        assert!(entries[2]["blockers"].to_string().contains("permission"));
        assert_eq!(engine.revision(), before);
    }

    #[test]
    fn catalog_ffi_compare_round_trips() {
        let engine = Engine::new();
        let revision = engine.revision();
        let request = json!({"dataset_ids": ["copernicus.glo-30", "aws.terrain-tiles"],
                             "area": {"kind": "map_extent"}});
        let reply = engine.catalog_compare(request.to_string()).unwrap();
        let direct = engine
            .with(|s| s.catalog_compare(serde_json::from_value(request).unwrap()))
            .unwrap();
        // The reply is the engine's JSON exactly, as the CLI's --json and
        // catalog.comparison.get print it.
        assert_eq!(reply, serde_json::to_string(&direct).unwrap());
        let value: serde_json::Value = serde_json::from_str(&reply).unwrap();
        assert_eq!(value["entries"][0]["native_resolution"]["value"], "30 m");
        assert_eq!(
            value["entries"][1]["native_resolution"]["value"],
            json!(null)
        );
        assert_eq!(engine.revision(), revision);
        assert!(engine.catalog_compare("{".into()).is_err());
        let one = json!({"dataset_ids": ["copernicus.glo-30"], "area": {"kind": "map_extent"}});
        assert!(engine.catalog_compare(one.to_string()).is_err());
    }
}
