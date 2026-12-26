//! Editable SVG import through the FFI (#907), as JSON text: each string is
//! the `carto_session` type serialized exactly (`schemas/art-svg.schema.json`),
//! as `carto art import-svg --json` prints it. The file is read and
//! converted before the session is locked, so a large file does not hold
//! the document.

use carto_session::{PreparedSvg, SessionError, SvgImportSpec};

use crate::{Engine, EngineError, NativeEditAdmission};
use std::sync::{Arc, Mutex};

/// A private, single-use import. The Apply button inserts the exact objects
/// and assets reviewed, even if the file changes or disappears. Dropping
/// the review (Cancel) publishes nothing.
#[derive(uniffi::Object)]
pub struct PreparedSvgReview {
    page_id: String,
    incarnation: String,
    revision: u64,
    prepared: Mutex<Option<PreparedSvg>>,
    report: String,
}

#[uniffi::export]
impl PreparedSvgReview {
    pub fn report_json(&self) -> String {
        self.report.clone()
    }
}

fn failed(e: serde_json::Error) -> EngineError {
    EngineError::from(SessionError::from(e))
}

impl Engine {
    fn review_svg(
        &self,
        incarnation: String,
        revision: u64,
        page_id: String,
        prepared: PreparedSvg,
    ) -> Result<Arc<PreparedSvgReview>, EngineError> {
        let report = serde_json::to_string(prepared.report()).map_err(failed)?;
        self.with(|s| s.check_page_snapshot(&incarnation, revision))?;
        Ok(Arc::new(PreparedSvgReview {
            page_id,
            incarnation,
            revision,
            report,
            prepared: Mutex::new(Some(prepared)),
        }))
    }
}

#[uniffi::export]
impl Engine {
    /// Called off the UI thread for one user-selected file.
    pub fn art_svg_prepare(
        &self,
        incarnation: String,
        revision: u64,
        page_id: String,
        path: String,
    ) -> Result<Arc<PreparedSvgReview>, EngineError> {
        self.with(|s| s.check_page_snapshot(&incarnation, revision))?;
        let prepared = PreparedSvg::read(&SvgImportSpec {
            path,
            at_pt: None,
            name: None,
            index: None,
        })?;
        self.review_svg(incarnation, revision, page_id, prepared)
    }

    /// The same bounded, single-use review for a native Paste action.
    /// The input is the selected clipboard representation, never a URL.
    pub fn art_svg_prepare_paste(
        &self,
        incarnation: String,
        revision: u64,
        page_id: String,
        bytes: Vec<u8>,
        in_place: bool,
    ) -> Result<Arc<PreparedSvgReview>, EngineError> {
        self.with(|s| s.check_page_snapshot(&incarnation, revision))?;
        let prepared = PreparedSvg::from_bytes(
            "Clipboard.svg",
            &bytes,
            &SvgImportSpec {
                path: String::new(),
                at_pt: Some(if in_place { [0., 0.] } else { [12., 12.] }),
                name: Some("Pasted SVG".into()),
                index: None,
            },
        )?;
        self.review_svg(incarnation, revision, page_id, prepared)
    }

    pub fn art_svg_apply(
        &self,
        admission: Arc<NativeEditAdmission>,
        review: Arc<PreparedSvgReview>,
    ) -> Result<String, EngineError> {
        self.with_native_edit(&admission, |s| {
            s.check_page_snapshot(&review.incarnation, review.revision)?;
            let prepared = review
                .prepared
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .take()
                .ok_or_else(|| {
                    SessionError::Other("Review the SVG again before importing.".into())
                })?;
            Ok(s.insert_svg(&review.page_id, prepared)?.art_id.to_string())
        })
    }

    /// What importing the SVG at `path` (absolute) would make, with nothing
    /// inserted: its `SvgImportReport` as JSON. A file that is malformed,
    /// too big, compressed or not an SVG is refused.
    pub fn art_svg_preview(&self, path: String) -> Result<String, EngineError> {
        let spec = SvgImportSpec {
            path,
            at_pt: None,
            name: None,
            index: None,
        };
        let prepared = PreparedSvg::read(&spec).map_err(EngineError::from)?;
        serde_json::to_string(prepared.report()).map_err(failed)
    }

    /// Import the SVG at an `SvgImportSpec` JSON object's `path` onto a
    /// page as one group, one undo step; its `SvgImportResult` (page, the
    /// group's id, the report) as JSON. A refused file or page changes
    /// nothing.
    pub fn art_svg_import(
        &self,
        page_id: String,
        spec_json: String,
    ) -> Result<String, EngineError> {
        let spec: SvgImportSpec = serde_json::from_str(&spec_json).map_err(failed)?;
        let (incarnation, revision) = self.with_infallible(|s| {
            (
                s.agent_document_control().incarnation_id().to_string(),
                s.revision(),
            )
        });
        let prepared = PreparedSvg::read(&spec).map_err(EngineError::from)?;
        let result = self.with(|s| {
            s.check_page_snapshot(&incarnation, revision)?;
            s.insert_svg(&page_id, prepared)
        })?;
        serde_json::to_string(&result).map_err(failed)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use crate::Engine;

    const ICON: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="20">
  <g id="pair"><rect width="16" height="16" fill="#cc3333"/>
  <circle cx="30" cy="8" r="8" fill="#336699"/></g>
  <text x="0" y="20">label</text>
</svg>"##;

    #[test]
    fn svgs_import_through_engine_json_and_undo_exactly() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("badge.svg");
        std::fs::write(&path, ICON).unwrap();
        let engine = Engine::new();
        let page: Value = serde_json::from_str(
            &engine
                .page_add(json!({"size_pt": [595.0, 842.0]}).to_string())
                .unwrap(),
        )
        .unwrap();
        let page_id = page["id"].as_str().unwrap().to_string();
        let report: Value = serde_json::from_str(
            &engine
                .art_svg_preview(path.to_string_lossy().into())
                .unwrap(),
        )
        .unwrap();
        assert_eq!(report["art_nodes"], json!(5));
        assert_eq!(report["size_pt"], json!([30.0, 15.0]));
        assert!(
            report["supported"]
                .as_array()
                .unwrap()
                .iter()
                .any(|entry| entry["code"] == "text")
        );
        let before = engine.art_list(Some(page_id.clone())).unwrap();
        let spec = json!({"path": path, "at_pt": [56.0, 56.0]});
        let result: Value = serde_json::from_str(
            &engine
                .art_svg_import(page_id.clone(), spec.to_string())
                .unwrap(),
        )
        .unwrap();
        assert_eq!(result["page_id"], json!(page_id));
        assert_eq!(result["report"], report);
        let group: Value = serde_json::from_str(
            &engine
                .art_get(result["art_id"].as_str().unwrap().to_string())
                .unwrap(),
        )
        .unwrap();
        assert_eq!(group["node"]["name"], "badge");
        assert_eq!(group["node"]["kind"]["type"], "group");
        engine.undo().unwrap();
        assert_eq!(engine.art_list(Some(page_id.clone())).unwrap(), before);
        // Malformed specs and files and unknown fields are errors, not
        // panics or changes.
        assert!(engine.art_svg_import(page_id.clone(), "{".into()).is_err());
        assert!(
            engine
                .art_svg_import(
                    page_id.clone(),
                    json!({"path": path, "zoom": 2}).to_string()
                )
                .is_err()
        );
        let broken = dir.path().join("broken.svg");
        std::fs::write(&broken, "<svg").unwrap();
        assert!(
            engine
                .art_svg_preview(broken.to_string_lossy().into())
                .is_err()
        );
        assert!(
            engine
                .art_svg_import(page_id.clone(), json!({"path": broken}).to_string())
                .is_err()
        );
        assert_eq!(engine.art_list(Some(page_id)).unwrap(), before);
    }
}
