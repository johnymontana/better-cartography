//! Reader publish profiles and the authoring check share the CLI's JSON representation.
use crate::{Engine, EngineError};

#[uniffi::export]
impl Engine {
    pub fn publish_profiles(&self) -> Result<String, EngineError> {
        self.with(|s| Ok(serde_json::to_string(s.publish_profiles())?))
    }

    pub fn set_publish_profile(&self, profile_json: String) -> Result<String, EngineError> {
        self.with(|s| {
            let profile = s.set_publish_profile_json(&profile_json)?;
            Ok(serde_json::to_string(&profile)?)
        })
    }

    pub fn remove_publish_profile(&self, profile_id: String) -> Result<(), EngineError> {
        self.with(|s| s.remove_publish_profile(&profile_id))
    }

    pub fn check_publish(&self, profile_id: String) -> Result<String, EngineError> {
        self.with(|s| Ok(serde_json::to_string(&s.check_publish(&profile_id)?)?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    #[test]
    fn publish_profile_ffi_checks_by_id_and_undo_restores_the_removed_profile() {
        let engine = Engine::new();
        let profiles =
            || serde_json::from_str::<Value>(&engine.publish_profiles().unwrap()).unwrap();
        let spec = json!({"name":"Field","destination":{"reader_map":{}}});
        let stored: Value =
            serde_json::from_str(&engine.set_publish_profile(spec.to_string()).unwrap()).unwrap();
        let id = stored["id"].as_str().unwrap();
        let revision = engine.revision();
        let report: Value =
            serde_json::from_str(&engine.check_publish(id.into()).unwrap()).unwrap();
        assert_eq!(report["profile_id"], id);
        assert!(engine.set_publish_profile("{".into()).is_err());
        assert_eq!(engine.revision(), revision);
        engine.remove_publish_profile(id.into()).unwrap();
        assert_eq!(profiles(), json!([]));
        assert!(engine.check_publish(id.into()).is_err());
        engine.undo().unwrap();
        assert_eq!(profiles(), json!([stored]));
    }
}
