//! Selection-bound path construction and group masks for the page inspector.
use std::sync::Arc;

use carto_core::art::boolean::BooleanOp;
use carto_core::art::{FillRule, MaskKind};
use serde::Deserialize;

use crate::{Engine, EngineError, NativeEditAdmission};

/// One operation on the exact operands shown by the page inspector. All
/// construction and eligibility rules live in the existing session commands.
#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum PathAction {
    Boolean {
        ids: Vec<String>,
        operation: BooleanOp,
    },
    Compound {
        ids: Vec<String>,
        rule: FillRule,
    },
    Separate {
        id: String,
    },
    Clip {
        id: String,
        by: String,
    },
    ReleaseClip {
        id: String,
    },
    Mask {
        id: String,
        by: String,
        kind: MaskKind,
        invert: bool,
        clip: bool,
    },
    ChangeMask {
        id: String,
        kind: MaskKind,
        invert: bool,
        clip: bool,
    },
    ReleaseMask {
        id: String,
    },
}

#[uniffi::export]
impl Engine {
    /// Replacement IDs in stack order, or none when the command is a no-op.
    pub fn art_path_action_native(
        &self,
        admission: Arc<NativeEditAdmission>,
        expected_revision: u64,
        action_json: String,
    ) -> Result<Vec<String>, EngineError> {
        use PathAction::*;
        let action =
            serde_json::from_str(&action_json).map_err(carto_session::SessionError::from)?;
        self.with_native_edit(&admission, |s| {
            s.check_revision(Some(expected_revision))?;
            let result = match action {
                Boolean { ids, operation } => s.art_boolean(operation, &ids)?,
                Compound { ids, rule } => s.art_compound_make(&ids, rule)?,
                Separate { id } => {
                    return Ok(s
                        .art_compound_release(&id)?
                        .into_iter()
                        .map(|r| r.node.id.to_string())
                        .collect());
                }
                Clip { id, by } => s.art_clip_make(&id, Some(&by))?,
                ReleaseClip { id } => s.art_clip_release(&id)?,
                Mask {
                    id,
                    by,
                    kind,
                    invert,
                    clip,
                } => s.art_mask_make(&id, Some(&by), kind, invert, clip)?,
                ChangeMask {
                    id,
                    kind,
                    invert,
                    clip,
                } => s.art_mask_set(&id, Some(kind), Some(invert), Some(clip))?,
                ReleaseMask { id } => s.art_mask_release(&id)?,
            };
            Ok(if s.revision() != expected_revision {
                vec![result.node.id.to_string()]
            } else {
                Vec::new()
            })
        })
    }
}

/// Additional read-only facts for the native inspector. Keep art_list and its
/// CLI JSON schema unchanged. The session still validates the actual edit.
#[derive(serde::Serialize)]
struct InspectorItem {
    #[serde(flatten)]
    item: carto_session::ArtRecord,
    can_clip: bool,
    can_mask: bool,
    can_compound: bool,
    can_boolean: bool,
}

#[uniffi::export]
impl Engine {
    pub fn art_inspector_list_native(&self, page_id: String) -> Result<String, EngineError> {
        use carto_core::art::{boolean, mask};

        let records = self.with(|s| s.art_list(Some(&page_id)))?;
        let items: Vec<_> = records
            .into_iter()
            .map(|item| {
                let node = &item.node;
                let outline = boolean::operand(node).ok();
                InspectorItem {
                    can_clip: mask::can_clip(node),
                    can_mask: mask::can_mask(node),
                    can_compound: outline.is_some(),
                    can_boolean: outline.is_some_and(|o| o.subpaths.iter().all(|p| p.closed)),
                    item,
                }
            })
            .collect();
        Ok(serde_json::to_string(&items).map_err(carto_session::SessionError::from)?)
    }
}
