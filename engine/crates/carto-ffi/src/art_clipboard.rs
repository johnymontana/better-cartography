//! The macOS host publishes one NSPasteboard item. No pasteboard access
//! is granted by the deterministic session transfer operations.
use crate::{Engine, EngineError, NativeEditAdmission};
use std::sync::Arc;

#[derive(uniffi::Record)]
pub struct ArtworkPasteboardItem {
    pub payload: String,
    pub svg: Vec<u8>,
    pub png: Vec<u8>,
    pub warnings: Vec<String>,
}

#[uniffi::export]
impl Engine {
    /// A cut checks locks before the host replaces anyone's clipboard.
    pub fn art_clipboard_copy(
        &self,
        incarnation: String,
        revision: u64,
        art_ids: Vec<String>,
        cut: bool,
    ) -> Result<ArtworkPasteboardItem, EngineError> {
        self.with(|s| {
            s.check_page_snapshot(&incarnation, revision)?;
            let item = s.art_clipboard_render(&art_ids, cut)?;
            Ok(ArtworkPasteboardItem {
                payload: item.payload,
                svg: item.svg,
                png: item.png,
                warnings: item.warnings,
            })
        })
    }

    /// Commit only the selected roots in the exact snapshot already published.
    pub fn art_clipboard_cut(
        &self,
        admission: Arc<NativeEditAdmission>,
        payload: String,
    ) -> Result<bool, EngineError> {
        self.with_native_edit(&admission, |s| s.art_clipboard_cut(&payload).map(|n| n > 0))
    }

    /// Bind the destination to the page and revision displayed before
    /// reading the pasteboard, which can invoke another app.
    pub fn art_clipboard_paste(
        &self,
        admission: Arc<NativeEditAdmission>,
        incarnation: String,
        revision: u64,
        page_id: String,
        payload: String,
        in_place: bool,
    ) -> Result<Vec<String>, EngineError> {
        self.with_native_edit(&admission, |s| {
            s.check_page_snapshot(&incarnation, revision)?;
            Ok(s.art_clipboard_paste(&page_id, &payload, in_place)?
                .into_iter()
                .map(|id| id.to_string())
                .collect())
        })
    }
}
