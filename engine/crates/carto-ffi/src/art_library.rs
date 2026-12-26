//! Native access to the document artwork library (#890).
use crate::{Engine, EngineError, NativeEditAdmission};
use std::sync::Arc;

#[uniffi::export]
impl Engine {
    pub fn art_library_list(&self) -> Result<String, EngineError> {
        self.with(|s| Ok(serde_json::to_string(&s.art_library_list())?))
    }
    pub fn art_library_preview(
        &self,
        incarnation: String,
        revision: u64,
        edit_json: String,
    ) -> Result<String, EngineError> {
        self.with(|s| {
            s.check_page_snapshot(&incarnation, revision)?;
            Ok(serde_json::to_string(
                &s.art_library_preview(serde_json::from_str(&edit_json)?)?,
            )?)
        })
    }
    pub fn art_library_apply(
        &self,
        admission: Arc<NativeEditAdmission>,
        incarnation: String,
        revision: u64,
        edit_json: String,
    ) -> Result<String, EngineError> {
        self.with_native_edit(&admission, |s| {
            s.check_page_snapshot(&incarnation, revision)?;
            Ok(serde_json::to_string(
                &s.art_library_apply(serde_json::from_str(&edit_json)?)?,
            )?)
        })
    }
}
