//! Pages and their artwork through the FFI (#837), as JSON text: each
//! string is the `carto_session` type serialized exactly
//! (`schemas/art.schema.json`), as `carto page|art --json` prints it, so
//! Swift decodes it with Codable types and composes no text of its own.
//! The Layout workspace (#841) reads and edits pages through these.

use carto_session::{
    ArtPatch, PagePatch, PageSpec, PathNodes, PathSpec, RectSpec, SessionError, TextPatch, TextSpec,
};

use crate::{Engine, EngineError};

fn failed(e: serde_json::Error) -> EngineError {
    EngineError::from(SessionError::from(e))
}

/// `value` as JSON text.
macro_rules! to_json {
    ($value:expr) => {
        serde_json::to_string(&$value).map_err(failed)
    };
}

/// `text` read as `$ty`.
macro_rules! from_json {
    ($text:expr, $ty:ty) => {
        serde_json::from_str::<$ty>(&$text).map_err(failed)
    };
}

#[uniffi::export]
impl Engine {
    /// The pages as a JSON array of `PageSummary`, in page order.
    pub fn page_list(&self) -> String {
        self.with_infallible(|s| serde_json::to_string(&s.page_list()))
            .unwrap_or_else(|_| "[]".into())
    }

    /// Add a page from a `PageSpec` JSON object, as one undo step; its
    /// `PageSummary` as JSON.
    pub fn page_add(&self, spec_json: String) -> Result<String, EngineError> {
        let spec = from_json!(spec_json, PageSpec)?;
        to_json!(self.with(|s| s.add_page(spec))?)
    }

    /// Change a page's setup from a `PagePatch` JSON object, as one undo
    /// step; `false` when nothing changes.
    pub fn page_set(&self, page_id: String, patch_json: String) -> Result<bool, EngineError> {
        let patch = from_json!(patch_json, PagePatch)?;
        self.with(|s| s.set_page(&page_id, patch))
    }

    /// Remove a page and its artwork, as one undo step.
    pub fn page_remove(&self, page_id: String) -> Result<(), EngineError> {
        self.with(|s| s.remove_page(&page_id))
    }

    /// Frames and other page targets used by surviving artwork or map layers.
    pub fn page_dependencies(&self, page_id: String) -> Result<String, EngineError> {
        to_json!(self.with(|s| s.page_dependencies(&page_id))?)
    }

    /// Duplicate the selected page and all frame-specific drawings in one step.
    pub fn page_duplicate_native(
        &self,
        admission: std::sync::Arc<crate::NativeEditAdmission>,
        incarnation: String,
        revision: u64,
        page_id: String,
    ) -> Result<String, EngineError> {
        to_json!(self.with_native_edit(&admission, |s| {
            s.check_page_snapshot(&incarnation, revision)?;
            s.duplicate_page(&page_id, None)
        })?)
    }

    /// Move to a zero-based final position. A stale drag cannot reorder a replacement document.
    pub fn page_move_native(
        &self,
        admission: std::sync::Arc<crate::NativeEditAdmission>,
        incarnation: String,
        revision: u64,
        page_id: String,
        index: u32,
    ) -> Result<bool, EngineError> {
        self.with_native_edit(&admission, |s| {
            s.check_page_snapshot(&incarnation, revision)?;
            s.move_page(&page_id, index as usize)
        })
    }

    /// Resolve the dependencies listed when the user opened the confirmation.
    pub fn page_remove_native(
        &self,
        admission: std::sync::Arc<crate::NativeEditAdmission>,
        incarnation: String,
        revision: u64,
        page_id: String,
        disposition_json: Option<String>,
    ) -> Result<(), EngineError> {
        let disposition = disposition_json
            .as_deref()
            .map(serde_json::from_str)
            .transpose()
            .map_err(failed)?;
        self.with_native_edit(&admission, |s| {
            s.check_page_snapshot(&incarnation, revision)?;
            s.remove_page_with(&page_id, disposition)
        })
    }

    /// The artwork of one page, or of every page when `page_id` is `None`,
    /// as a JSON array of `ArtRecord`.
    pub fn art_list(&self, page_id: Option<String>) -> Result<String, EngineError> {
        to_json!(self.with(|s| s.art_list(page_id.as_deref()))?)
    }

    /// One node's `ArtRecord` as JSON.
    pub fn art_get(&self, art_id: String) -> Result<String, EngineError> {
        to_json!(self.with(|s| s.art_get(&art_id))?)
    }

    /// Put a rectangle from a `RectSpec` JSON object on a page, as one undo
    /// step; its `ArtRecord` as JSON.
    pub fn art_add_rect(&self, page_id: String, spec_json: String) -> Result<String, EngineError> {
        let spec = from_json!(spec_json, RectSpec)?;
        to_json!(self.with(|s| s.add_rect(&page_id, spec))?)
    }

    /// Put a Bézier path from a `PathSpec` JSON object (nodes as `subpaths`
    /// or SVG path data as `svg_d`) on a page, as one undo step; its
    /// `ArtRecord` as JSON (#842).
    pub fn art_add_path(&self, page_id: String, spec_json: String) -> Result<String, EngineError> {
        let spec = from_json!(spec_json, PathSpec)?;
        to_json!(self.with(|s| s.add_path(&page_id, spec))?)
    }

    /// Publish a shape drag against its originating page revision.
    pub fn art_add_shape(
        &self,
        admission: std::sync::Arc<crate::NativeEditAdmission>,
        expected_revision: u64,
        page_id: String,
        spec_json: String,
    ) -> Result<String, EngineError> {
        let spec = from_json!(spec_json, carto_session::ShapeSpec)?;
        to_json!(self.with_native_edit(&admission, |s| {
            s.check_revision(Some(expected_revision))?;
            s.add_shape(&page_id, spec)
        })?)
    }

    /// Change one shape parameter against the inspected document revision.
    pub fn art_set_shape(
        &self,
        admission: std::sync::Arc<crate::NativeEditAdmission>,
        expected_revision: u64,
        art_id: String,
        patch_json: String,
    ) -> Result<bool, EngineError> {
        let patch = from_json!(patch_json, ArtPatch)?;
        self.with_native_edit(&admission, |s| {
            s.check_revision(Some(expected_revision))?;
            s.set_art(&art_id, patch)
        })
    }

    /// Replace shape parameters with editable Bézier nodes, retaining the artwork ID.
    pub fn art_expand_shape(
        &self,
        admission: std::sync::Arc<crate::NativeEditAdmission>,
        expected_revision: u64,
        art_id: String,
    ) -> Result<String, EngineError> {
        to_json!(self.with_native_edit(&admission, |s| {
            s.check_revision(Some(expected_revision))?;
            s.expand_shape(&art_id)
        })?)
    }

    /// Add an editable schematic to the inspected page, in one undo step.
    pub fn art_add_fire_finder(
        &self,
        admission: std::sync::Arc<crate::NativeEditAdmission>,
        expected_revision: u64,
        page_id: String,
        placement_json: String,
    ) -> Result<String, EngineError> {
        let placement = from_json!(placement_json, carto_session::FireFinderPlacement)?;
        to_json!(self.with_native_edit(&admission, |s| {
            s.check_revision(Some(expected_revision))?;
            s.add_fire_finder(&page_id, placement)
        })?)
    }

    /// Publish a pen draft against its originating document and revision.
    pub fn art_add_path_native(
        &self,
        admission: std::sync::Arc<crate::NativeEditAdmission>,
        expected_revision: u64,
        page_id: String,
        spec_json: String,
    ) -> Result<String, EngineError> {
        let spec = from_json!(spec_json, PathSpec)?;
        to_json!(self.with_native_edit(&admission, |s| {
            s.check_revision(Some(expected_revision))?;
            s.add_path(&page_id, spec)
        })?)
    }

    /// One path's `PathRecord` as JSON: its record, SVG path data, local
    /// bounds and node count (#842).
    pub fn art_path_get(&self, art_id: String) -> Result<String, EngineError> {
        to_json!(self.with(|s| s.path_get(&art_id))?)
    }

    /// Replace a path's nodes from a `PathNodes` JSON object, as one undo
    /// step; `false` when nothing changes. Refused for a locked node and a
    /// node that is not a path (#842).
    pub fn art_path_set_nodes(
        &self,
        art_id: String,
        nodes_json: String,
    ) -> Result<bool, EngineError> {
        let nodes = from_json!(nodes_json, PathNodes)?;
        self.with(|s| s.set_path_nodes(&art_id, nodes))
    }

    /// Put point text from a `TextSpec` JSON object (`at_pt`, `content`,
    /// `font: {family, size_pt, weight?, italic?}`, `align?`, `tracking_pt?`,
    /// `fill?`) on a page, as one undo step; its `ArtRecord` as JSON (#845).
    pub fn art_add_text(&self, page_id: String, spec_json: String) -> Result<String, EngineError> {
        let spec = from_json!(spec_json, TextSpec)?;
        to_json!(self.with(|s| s.add_text(&page_id, spec))?)
    }

    /// Publish a new native text draft only while its original edit scope
    /// is still active, including at the final History publication point.
    pub fn art_add_text_native(
        &self,
        admission: std::sync::Arc<crate::NativeEditAdmission>,
        page_id: String,
        spec_json: String,
    ) -> Result<String, EngineError> {
        let spec = from_json!(spec_json, TextSpec)?;
        to_json!(self.with_native_edit(&admission, |s| s.add_text(&page_id, spec))?)
    }

    /// Compare the original UTF-8 text and apply the draft under one lock.
    pub fn art_text_set_content_native(
        &self,
        admission: std::sync::Arc<crate::NativeEditAdmission>,
        art_id: String,
        original: String,
        content: String,
    ) -> Result<bool, EngineError> {
        self.with_native_edit(&admission, |s| {
            s.set_text_content_if_current(&art_id, &original, content)
        })
    }

    /// One text's `TextRecord` as JSON: its record and its layout by the
    /// label shaper (lines, glyph box, requested and resolved family) (#845).
    pub fn art_text_get(&self, art_id: String) -> Result<String, EngineError> {
        to_json!(self.with(|s| s.text_get(&art_id))?)
    }

    /// Change a text's content, font, alignment or tracking from a
    /// `TextPatch` JSON object, as one undo step; `false` when nothing
    /// changes. Refused for a locked node and a node that is not text
    /// (#845).
    pub fn art_text_set(&self, art_id: String, patch_json: String) -> Result<bool, EngineError> {
        let patch = from_json!(patch_json, TextPatch)?;
        self.with(|s| s.set_text(&art_id, patch))
    }

    /// Edit a node from an `ArtPatch` JSON object (`"fill": null` removes
    /// the fill), as one undo step; `false` when nothing changes. Refused
    /// for a locked node.
    pub fn art_set(&self, art_id: String, patch_json: String) -> Result<bool, EngineError> {
        let patch = from_json!(patch_json, ArtPatch)?;
        self.with(|s| s.set_art(&art_id, patch))
    }

    /// Lock or unlock a node, as one undo step; `false` when unchanged.
    pub fn art_set_locked(&self, art_id: String, locked: bool) -> Result<bool, EngineError> {
        self.with(|s| s.set_art_locked(&art_id, locked))
    }

    /// Remove nodes as one undo step; how many were removed.
    pub fn art_remove(&self, art_ids: Vec<String>) -> Result<u32, EngineError> {
        self.with(|s| {
            let ids: Vec<&str> = art_ids.iter().map(String::as_str).collect();
            s.remove_art(&ids)
                .map(|n| u32::try_from(n).unwrap_or(u32::MAX))
        })
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use serde_json::{Value, json};

    use crate::{ChangeEvent, ChangeFacet, ChangeObserver, Engine};

    #[derive(Default)]
    struct Recorder(Mutex<Vec<ChangeEvent>>);

    impl ChangeObserver for Recorder {
        fn document_changed(&self, event: ChangeEvent) {
            self.0.lock().unwrap().push(event);
        }
    }

    #[test]
    fn fire_finder_and_anchor_edit_require_the_observed_writable_document() {
        let engine = Engine::new();
        let page: Value = serde_json::from_str(
            &engine
                .page_add(json!({"size_pt":[900,700]}).to_string())
                .unwrap(),
        )
        .unwrap();
        let id = page["id"].as_str().unwrap().to_string();
        let owner = engine.document_lifecycle_control();
        let admission = owner.begin_native_edit().unwrap();
        let insert =
            |rev| engine.art_add_fire_finder(admission.clone(), rev, id.clone(), "{}".into());
        let rev = engine.revision();
        assert!(insert(rev - 1).is_err());
        engine.set_terrain_writable(false).unwrap();
        assert!(insert(rev).is_err());
        assert_eq!(engine.revision(), rev);
        engine.set_terrain_writable(true).unwrap();
        let group: Value = serde_json::from_str(&insert(rev).unwrap()).unwrap();
        let ray = group["node"]["kind"]["children"][2]["kind"]["children"]
            .as_array()
            .unwrap()
            .iter()
            .find(|n| n["name"] == "Station A · bearing 045")
            .unwrap()["id"]
            .as_str()
            .unwrap();
        let before = engine.art_path_get(ray.into()).unwrap();
        let movement = || crate::art_path_edit::NativePathNodeMove {
            art_id: ray.into(),
            node_id: 1,
            part: "anchor".into(),
            x_pt: Some(450.),
            y_pt: None,
        };
        let move_at = |rev| engine.art_path_node_move_native(admission.clone(), rev, movement());
        assert!(move_at(rev).is_err());
        let rev = engine.revision();
        engine.set_terrain_writable(false).unwrap();
        assert!(move_at(rev).is_err());
        assert_eq!(engine.art_path_get(ray.into()).unwrap(), before);
        engine.set_terrain_writable(true).unwrap();
        assert!(move_at(rev).unwrap());
        engine.undo().unwrap();
        assert_eq!(engine.art_path_get(ray.into()).unwrap(), before);
        let rev = engine.revision();
        owner.invalidate();
        assert!(move_at(rev).is_err());
        assert!(insert(rev).is_err());
        assert_eq!(engine.revision(), rev);
        admission.finish();
    }

    #[test]
    fn pages_and_rects_round_trip_engine_json_and_report_the_page_facet() {
        let engine = Engine::new();
        let recorder = Arc::new(Recorder::default());
        engine.set_change_observer(Some(recorder.clone()));
        assert_eq!(engine.page_list(), "[]");
        let page: Value = serde_json::from_str(
            &engine
                .page_add(json!({"size_pt": [595.0, 842.0], "name": "Sheet"}).to_string())
                .unwrap(),
        )
        .unwrap();
        let page_id = page["id"].as_str().unwrap().to_string();
        assert_eq!(page["item_count"], 0);
        let list: Value = serde_json::from_str(&engine.page_list()).unwrap();
        assert_eq!(list, json!([page]));
        let record: Value = serde_json::from_str(
            &engine
                .art_add_rect(
                    page_id.clone(),
                    json!({"at_pt": [10.0, 20.0], "size_pt": [30.0, 40.0], "fill": "#c33"})
                        .to_string(),
                )
                .unwrap(),
        )
        .unwrap();
        let art = record["node"]["id"].as_str().unwrap().to_string();
        assert_eq!(record["node"]["appearance"]["fill"]["color"], "#cc3333");
        assert_eq!(
            serde_json::from_str::<Value>(&engine.art_get(art.clone()).unwrap()).unwrap(),
            record
        );
        assert_eq!(
            serde_json::from_str::<Value>(&engine.art_list(Some(page_id.clone())).unwrap())
                .unwrap(),
            json!([record])
        );
        assert!(
            engine
                .art_set(art.clone(), json!({"fill": null}).to_string())
                .unwrap()
        );
        let edited: Value = serde_json::from_str(&engine.art_get(art.clone()).unwrap()).unwrap();
        assert_eq!(edited["node"]["appearance"]["fill"], Value::Null);
        assert!(
            engine
                .page_set(page_id.clone(), json!({"bleed_pt": 9.0}).to_string())
                .unwrap()
        );
        assert!(engine.art_set_locked(art.clone(), true).unwrap());
        assert!(
            engine
                .art_set(art.clone(), json!({"visible": false}).to_string())
                .is_err()
        );
        assert!(engine.art_remove(vec![art.clone()]).is_err());
        assert!(engine.art_set_locked(art.clone(), false).unwrap());
        assert_eq!(engine.art_remove(vec![art.clone(), art]).unwrap(), 1);
        engine.page_remove(page_id).unwrap();
        assert_eq!(engine.page_list(), "[]");
        // Malformed JSON is an error, not a panic.
        assert!(engine.page_add("{".into()).is_err());
        assert!(engine.page_add(json!({"size": "A4"}).to_string()).is_err());
        let events = recorder.0.lock().unwrap();
        // Page, rect, fill, setup, lock, unlock, remove art, remove page.
        assert_eq!(events.len(), 8, "one event per commit, none for a refusal");
        assert!(
            events
                .iter()
                .all(|e| e.document == [ChangeFacet::Page] && e.layers.is_empty())
        );
    }

    #[test]
    fn paths_round_trip_engine_json_and_undo_exactly() {
        let engine = Engine::new();
        let page: Value = serde_json::from_str(
            &engine
                .page_add(json!({"size_pt": [595.0, 842.0]}).to_string())
                .unwrap(),
        )
        .unwrap();
        let page_id = page["id"].as_str().unwrap().to_string();
        let record: Value = serde_json::from_str(
            &engine
                .art_add_path(
                    page_id.clone(),
                    json!({"svg_d": "M10 10 C40 0 60 40 90 10", "stroke": "#000"}).to_string(),
                )
                .unwrap(),
        )
        .unwrap();
        let art = record["node"]["id"].as_str().unwrap().to_string();
        assert_eq!(record["node"]["kind"]["type"], "path");
        let path: Value = serde_json::from_str(&engine.art_path_get(art.clone()).unwrap()).unwrap();
        assert_eq!(path["svg_d"], "M10 10 C40 0 60 40 90 10");
        assert_eq!(path["node"], record["node"]);
        let before = engine.art_get(art.clone()).unwrap();
        assert!(
            engine
                .art_path_set_nodes(
                    art.clone(),
                    json!({"svg_d": "M0 0 L5 5 L0 5 Z"}).to_string()
                )
                .unwrap()
        );
        assert_ne!(engine.art_get(art.clone()).unwrap(), before);
        engine.undo().unwrap();
        assert_eq!(
            engine.art_get(art.clone()).unwrap(),
            before,
            "undo restores the nodes"
        );
        // Bad nodes and malformed JSON are errors, not panics or changes.
        assert!(
            engine
                .art_path_set_nodes(art.clone(), json!({"svg_d": "M0 0"}).to_string())
                .is_err()
        );
        assert!(engine.art_path_set_nodes(art.clone(), "{".into()).is_err());
        assert!(engine.art_add_path(page_id, json!({}).to_string()).is_err());
        assert_eq!(engine.art_get(art).unwrap(), before);
    }

    #[test]
    fn point_text_round_trips_engine_json_byte_for_byte_and_undoes_exactly() {
        // Decomposed Å, Greek with combining marks, Japanese on a second line.
        let content = "A\u{30A}lesund Ο\u{313}\u{301}λυμπος\n槍ヶ岳";
        let engine = Engine::new();
        let page: Value = serde_json::from_str(
            &engine
                .page_add(json!({"size_pt": [595.0, 842.0]}).to_string())
                .unwrap(),
        )
        .unwrap();
        let page_id = page["id"].as_str().unwrap().to_string();
        let record: Value = serde_json::from_str(
            &engine
                .art_add_text(
                    page_id.clone(),
                    json!({"at_pt": [85.0, 71.0], "content": content,
                        "font": {"family": "Georgia", "size_pt": 48.0}, "align": "center"})
                    .to_string(),
                )
                .unwrap(),
        )
        .unwrap();
        let art = record["node"]["id"].as_str().unwrap().to_string();
        assert_eq!(record["node"]["kind"]["type"], "text");
        assert_eq!(
            record["node"]["kind"]["content"]
                .as_str()
                .unwrap()
                .as_bytes(),
            content.as_bytes()
        );
        let text: Value = serde_json::from_str(&engine.art_text_get(art.clone()).unwrap()).unwrap();
        assert_eq!(text["node"], record["node"]);
        assert_eq!(text["layout"]["lines"].as_array().unwrap().len(), 2);
        let before = engine.art_get(art.clone()).unwrap();
        assert!(
            engine
                .art_text_set(
                    art.clone(),
                    json!({"content": "\u{C5}lesund", "font": {"size_pt": 24.0}}).to_string()
                )
                .unwrap()
        );
        assert_ne!(engine.art_get(art.clone()).unwrap(), before);
        engine.undo().unwrap();
        assert_eq!(
            engine.art_get(art.clone()).unwrap(),
            before,
            "undo restores the bytes"
        );
        // Bad text and malformed JSON are errors, not panics or changes.
        assert!(
            engine
                .art_text_set(art.clone(), json!({"content": ""}).to_string())
                .is_err()
        );
        assert!(engine.art_text_set(art.clone(), "{".into()).is_err());
        assert!(
            engine
                .art_add_text(page_id, json!({"content": "x"}).to_string())
                .is_err()
        );
        let revision = engine.revision();
        let owner = engine.document_lifecycle_control();
        let admission = owner.begin_native_edit().unwrap();
        assert!(
            engine
                .art_text_set_content_native(
                    admission.clone(),
                    art.clone(),
                    "old title".into(),
                    "replacement".into()
                )
                .is_err()
        );
        owner.invalidate();
        assert!(
            engine
                .art_text_set_content_native(
                    admission.clone(),
                    art.clone(),
                    content.into(),
                    "replacement".into()
                )
                .is_err()
        );
        admission.finish();
        assert_eq!(engine.revision(), revision);
        assert_eq!(engine.art_get(art).unwrap(), before);
    }
}
