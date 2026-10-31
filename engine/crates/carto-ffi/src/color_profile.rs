//! The document's colour profiles through the FFI (#860), as JSON text:
//! each string is the `carto_session` type serialized exactly
//! (`schemas/art.schema.json`'s `ColorProfileInfo`, `ProfileRequest` and
//! `ProfileReport`), as `carto color profile … --json` prints it. A later
//! document colour settings sheet reads and edits them through these.

use carto_session::{ProfileRequest, SessionError};

use crate::{Engine, EngineError};

fn failed(e: serde_json::Error) -> EngineError {
    EngineError::from(SessionError::from(e))
}

#[uniffi::export]
impl Engine {
    /// The document's colour settings and whether its profiles resolve, as
    /// a `ColorProfileInfo` JSON object.
    pub fn color_profile_inspect(&self) -> String {
        self.with_infallible(|s| serde_json::to_string(&s.color_profile_inspect()))
            .unwrap_or_else(|_| "{}".into())
    }

    /// Assign the working CMYK profile from a `ProfileRequest` JSON object
    /// (`{"to": "asset:press.icc"}`, or `"none"`), as one undo step that
    /// keeps every value; with `preview`, change nothing. The
    /// `ProfileReport` as JSON.
    pub fn color_profile_assign(
        &self,
        request_json: String,
        preview: bool,
    ) -> Result<String, EngineError> {
        let request: ProfileRequest = serde_json::from_str(&request_json).map_err(failed)?;
        let report = self.with(|s| s.color_profile_assign(request, preview))?;
        serde_json::to_string(&report).map_err(failed)
    }

    /// Convert to the CMYK profile of a `ProfileRequest` JSON object, as one
    /// undo step that rewrites every value read in the working profile;
    /// with `preview`, change nothing. The `ProfileReport` as JSON.
    pub fn color_profile_convert(
        &self,
        request_json: String,
        preview: bool,
    ) -> Result<String, EngineError> {
        let request: ProfileRequest = serde_json::from_str(&request_json).map_err(failed)?;
        let report = self.with(|s| s.color_profile_convert(request, preview))?;
        serde_json::to_string(&report).map_err(failed)
    }
}
