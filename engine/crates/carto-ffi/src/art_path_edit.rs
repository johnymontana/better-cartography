//! Node editing of page paths through the FFI (#861): move a node's anchor
//! or handle in page points, set its mode, insert and delete nodes, and
//! close, open, split, join and reverse subpaths, each one undo step
//! (`carto_session::art_path_edit`). Nodes are named by their stable ids,
//! as `Engine.art_path_get`'s `page_nodes` report them. The Layout
//! canvas's anchor tool calls these; the `art.path_node.*` and
//! `art.subpath.*` rows and `carto art node|path` run the same methods.

use carto_core::art::NodeMode;
use carto_core::art::path_edit::NodePart;
use carto_session::{SessionError, ValidationProblem};

use crate::{Engine, EngineError};

/// `value` parsed, or a validation error at `/<name>`.
fn parsed<T: std::str::FromStr<Err = String>>(name: &str, value: &str) -> Result<T, EngineError> {
    value.parse().map_err(|message| {
        EngineError::from(SessionError::Validation(vec![ValidationProblem {
            path: format!("/{name}"),
            code: "format".into(),
            message,
        }]))
    })
}

/// One observed anchor or control handle, moved in trim-relative page coordinates.
#[derive(uniffi::Record)]
pub struct NativePathNodeMove {
    pub art_id: String,
    pub node_id: u32,
    pub part: String,
    pub x_pt: Option<f64>,
    pub y_pt: Option<f64>,
}

#[uniffi::export]
impl Engine {
    pub fn art_path_node_move_native(
        &self,
        admission: std::sync::Arc<crate::NativeEditAdmission>,
        expected_revision: u64,
        movement: NativePathNodeMove,
    ) -> Result<bool, EngineError> {
        let part = parsed("part", &movement.part)?;
        self.with_native_edit(&admission, |s| {
            s.check_revision(Some(expected_revision))?;
            s.path_node_move(
                &movement.art_id,
                movement.node_id,
                part,
                movement.x_pt,
                movement.y_pt,
            )
        })
    }

    /// Move `part` (`anchor`, `in` or `out`) of node `node_id` of path
    /// `art_id` to `x_pt`, `y_pt` on the page (either kept when `None`), as
    /// one undo step; an anchor carries its handles and a handle keeps the
    /// node's mode. `false`, and no step, when it is already there.
    pub fn art_path_node_move(
        &self,
        art_id: String,
        node_id: u32,
        part: String,
        x_pt: Option<f64>,
        y_pt: Option<f64>,
    ) -> Result<bool, EngineError> {
        let part: NodePart = parsed("part", &part)?;
        self.with(|s| s.path_node_move(&art_id, node_id, part, x_pt, y_pt))
    }

    /// Set node `node_id`'s mode (`corner`, `smooth` or `symmetric`) as one
    /// undo step; `false`, and no step, when nothing changes.
    pub fn art_path_node_set_mode(
        &self,
        art_id: String,
        node_id: u32,
        mode: String,
    ) -> Result<bool, EngineError> {
        let mode: NodeMode = parsed("mode", &mode)?;
        self.with(|s| s.path_node_set_mode(&art_id, node_id, mode))
    }

    /// Insert a node at `t` (0 < t < 1) of the segment that starts at node
    /// `node_id`, keeping the drawn geometry, as one undo step; the new
    /// node's id.
    pub fn art_path_node_insert(
        &self,
        art_id: String,
        node_id: u32,
        t: f64,
    ) -> Result<u32, EngineError> {
        self.with(|s| s.path_node_insert(&art_id, node_id, t))
    }

    /// Delete node `node_id` as one undo step; refused for one of a
    /// subpath's last two nodes.
    pub fn art_path_node_delete(&self, art_id: String, node_id: u32) -> Result<bool, EngineError> {
        self.with(|s| s.path_node_delete(&art_id, node_id))
    }

    /// Split path `art_id` at node `node_id` as one undo step; the id of the
    /// node's copy.
    pub fn art_path_split(&self, art_id: String, node_id: u32) -> Result<u32, EngineError> {
        self.with(|s| s.path_split(&art_id, node_id))
    }

    /// Join end nodes `node_id` and `other_node_id` of open subpaths as one
    /// undo step.
    pub fn art_path_join(
        &self,
        art_id: String,
        node_id: u32,
        other_node_id: u32,
    ) -> Result<bool, EngineError> {
        self.with(|s| s.path_join(&art_id, node_id, other_node_id))
    }

    /// Close the subpath holding node `node_id` as one undo step; `false`
    /// when it is closed.
    pub fn art_path_close(&self, art_id: String, node_id: u32) -> Result<bool, EngineError> {
        self.with(|s| s.path_close(&art_id, node_id))
    }

    /// Open the subpath holding node `node_id` as one undo step; `false`
    /// when it is open.
    pub fn art_path_open(&self, art_id: String, node_id: u32) -> Result<bool, EngineError> {
        self.with(|s| s.path_open(&art_id, node_id))
    }

    /// Reverse the subpath holding node `node_id`, or every subpath when
    /// `None`, as one undo step.
    pub fn art_path_reverse(
        &self,
        art_id: String,
        node_id: Option<u32>,
    ) -> Result<bool, EngineError> {
        self.with(|s| s.path_reverse(&art_id, node_id))
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use crate::Engine;

    fn parse(s: String) -> Value {
        serde_json::from_str(&s).unwrap()
    }

    #[test]
    fn node_edits_round_trip_page_points_and_undo() {
        let engine = Engine::new();
        let page = parse(
            engine
                .page_add(json!({"size_pt": [595.0, 842.0]}).to_string())
                .unwrap(),
        );
        let page_id = page["id"].as_str().unwrap().to_string();
        let added = parse(
            engine
                .art_add_path(
                    page_id,
                    json!({"svg_d": "M10 10 C40 0 60 40 90 10", "stroke": "#000000"}).to_string(),
                )
                .unwrap(),
        );
        let id = added["node"]["id"].as_str().unwrap().to_string();
        let before = parse(engine.project_json().unwrap());
        assert!(
            engine
                .art_path_node_set_mode(id.clone(), 1, "smooth".into())
                .unwrap()
        );
        let x = 50.0 * 72.0 / 25.4;
        assert!(
            engine
                .art_path_node_move(id.clone(), 1, "anchor".into(), Some(x), None)
                .unwrap()
        );
        let path = parse(engine.art_path_get(id.clone()).unwrap());
        assert_eq!(path["page_nodes"][0]["p"], json!([x, 10.0]));
        assert_eq!(path["page_nodes"][0]["mode"], "smooth");
        assert_eq!(engine.art_path_node_insert(id.clone(), 1, 0.5).unwrap(), 3);
        assert!(engine.art_path_node_delete(id.clone(), 3).unwrap());
        assert!(engine.art_path_split(id.clone(), 2).is_err(), "an end");
        assert!(engine.art_path_close(id.clone(), 1).unwrap());
        assert!(engine.art_path_open(id.clone(), 1).unwrap());
        assert!(engine.art_path_reverse(id.clone(), None).unwrap());
        assert!(engine.art_path_join(id.clone(), 1, 2).unwrap());
        for _ in 0..8 {
            engine.undo().unwrap();
        }
        let undone = parse(engine.project_json().unwrap());
        assert_eq!(undone["pages"], before["pages"]);
        // Malformed input is an error, not a panic.
        assert!(
            engine
                .art_path_node_move(id.clone(), 1, "knob".into(), None, None)
                .is_err()
        );
        assert!(
            engine
                .art_path_node_set_mode(id.clone(), 1, "curvy".into())
                .is_err()
        );
        assert!(engine.art_path_node_insert("nope".into(), 1, 0.5).is_err());
    }
}
