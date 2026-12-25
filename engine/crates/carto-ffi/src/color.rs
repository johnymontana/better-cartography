//! Document swatches through the FFI (#854), as JSON text: each string is
//! the `carto_session` type serialized exactly (`schemas/art.schema.json`'s
//! `Swatch`, `SwatchSpec` and `SwatchPatch`), as `carto color swatch
//! --json` prints it. The swatch inspector (#880) reads and edits them
//! through these.

use carto_session::{SessionError, SwatchPatch, SwatchSpec};

use crate::{Engine, EngineError};

fn failed(e: serde_json::Error) -> EngineError {
    EngineError::from(SessionError::from(e))
}

#[uniffi::export]
impl Engine {
    /// All uses are computed against one revision, including hidden slots
    /// in a symbol or a style. Repeated stops count as one affected slot.
    pub fn swatch_usage(&self, expected_revision: u64) -> Result<String, EngineError> {
        self.with(|s| {
            s.check_revision(Some(expected_revision))?;
            let project = s.project();
            Ok(serde_json::to_string(&project.swatch_usage())?)
        })
    }

    /// The review and the write must refer to the same live history.
    pub fn color_edit_native(
        &self,
        admission: std::sync::Arc<crate::NativeEditAdmission>,
        expected_revision: u64,
        action: String,
        swatch_id: String,
        arguments: String,
    ) -> Result<bool, EngineError> {
        self.with_native_edit(&admission, |s| {
            s.check_revision(Some(expected_revision))?;
            match action.as_str() {
                "add" => s
                    .swatch_add(serde_json::from_str(&arguments)?)
                    .map(|_| true),
                "edit" => s.swatch_set(&swatch_id, serde_json::from_str(&arguments)?),
                "remove" => {
                    let replacement: Option<String> = serde_json::from_str(&arguments)?;
                    if let Some(id) = replacement {
                        s.swatch_replace(&swatch_id, &id)?;
                    } else {
                        s.swatch_remove(&swatch_id)?;
                    }
                    Ok(true)
                }
                "assign" => s
                    .color_profile_assign(serde_json::from_str(&arguments)?, false)
                    .map(|r| r.applied),
                "convert" => s
                    .color_profile_convert(serde_json::from_str(&arguments)?, false)
                    .map(|r| r.applied),
                _ => Err(SessionError::Constraint("Unknown colour edit.".into())),
            }
        })
    }

    /// The document's swatches as a JSON array of `Swatch`, in order.
    pub fn swatch_list(&self) -> String {
        self.with_infallible(|s| serde_json::to_string(&s.swatch_list()))
            .unwrap_or_else(|_| "[]".into())
    }

    /// Add a swatch from a `SwatchSpec` JSON object, as one undo step; the
    /// new `Swatch` as JSON.
    pub fn swatch_add(&self, spec_json: String) -> Result<String, EngineError> {
        let spec: SwatchSpec = serde_json::from_str(&spec_json).map_err(failed)?;
        let swatch = self.with(|s| s.swatch_add(spec))?;
        serde_json::to_string(&swatch).map_err(failed)
    }

    /// Edit a swatch from a `SwatchPatch` JSON object, as one undo step that
    /// also repaints every fill and stroke linked to it; `false` when
    /// nothing changes.
    pub fn swatch_set(&self, swatch_id: String, patch_json: String) -> Result<bool, EngineError> {
        let patch: SwatchPatch = serde_json::from_str(&patch_json).map_err(failed)?;
        self.with(|s| s.swatch_set(&swatch_id, patch))
    }

    /// Remove a swatch, as one undo step; paints linked to it keep their
    /// colour and are unlinked.
    pub fn swatch_remove(&self, swatch_id: String) -> Result<(), EngineError> {
        self.with(|s| s.swatch_remove(&swatch_id))
    }
}
