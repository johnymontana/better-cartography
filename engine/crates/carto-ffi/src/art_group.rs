//! Groups of page artwork through the FFI (#855), as JSON text: group,
//! ungroup and move a node into or out of a group, each one undo step, and
//! the hit test the Layout canvas's isolation and lock refusals use. Each
//! string is the `carto_session` type serialized exactly
//! (`schemas/art.schema.json`, `schemas/art-select.schema.json`), as
//! `carto art group|ungroup|reparent --json` prints it.

use carto_session::SessionError;

use crate::{Engine, EngineError};

fn failed(e: serde_json::Error) -> EngineError {
    EngineError::from(SessionError::from(e))
}

#[uniffi::export]
impl Engine {
    /// Put sibling nodes into a new group named `name` ("Group <n>" when
    /// `None`), as one undo step; the group's `ArtRecord` JSON.
    pub fn art_group(
        &self,
        art_ids: Vec<String>,
        name: Option<String>,
    ) -> Result<String, EngineError> {
        let record = self.with(|s| s.art_group(&art_ids, name.as_deref()))?;
        serde_json::to_string(&record).map_err(failed)
    }

    /// Put a group's children in its place, as one undo step; their
    /// `ArtRecord`s as a JSON array, bottom first.
    pub fn art_ungroup(&self, art_id: String) -> Result<String, EngineError> {
        let records = self.with(|s| s.art_ungroup(&art_id))?;
        serde_json::to_string(&records).map_err(failed)
    }

    /// Move a node into group `parent_id` (the page's top level when
    /// `None`) at `index` among its new siblings (on top when `None`),
    /// keeping where it is on the page, as one undo step; its `ArtRecord`
    /// JSON. No step when it is already there.
    pub fn art_reparent(
        &self,
        art_id: String,
        parent_id: Option<String>,
        index: Option<u32>,
    ) -> Result<String, EngineError> {
        let index = index.map(|i| i as usize);
        let record = self.with(|s| s.art_reparent(&art_id, parent_id.as_deref(), index))?;
        serde_json::to_string(&record).map_err(failed)
    }

    /// [`art_hit`](Engine::art_hit) scoped to the children of group
    /// `within` (the page's top level when `None`), reporting locked nodes
    /// too when `include_locked`: `ArtHits` JSON.
    pub fn art_hit_scoped(
        &self,
        page_id: String,
        x_pt: f64,
        y_pt: f64,
        tolerance_pt: f64,
        within: Option<String>,
        include_locked: bool,
    ) -> Result<String, EngineError> {
        let hits = self.with(|s| {
            s.art_hit_scoped(
                &page_id,
                [x_pt, y_pt],
                tolerance_pt,
                within.as_deref(),
                include_locked,
            )
        })?;
        serde_json::to_string(&hits).map_err(failed)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use crate::Engine;

    #[test]
    fn group_ungroup_reparent_and_scoped_hits_round_trip_engine_json() {
        let engine = Engine::new();
        let page: Value = serde_json::from_str(
            &engine
                .page_add(json!({"size_pt": [595.0, 842.0]}).to_string())
                .unwrap(),
        )
        .unwrap();
        let page_id = page["id"].as_str().unwrap().to_string();
        let add = |x: f64| -> String {
            let r: Value = serde_json::from_str(
                &engine
                    .art_add_rect(
                        page_id.clone(),
                        json!({"at_pt": [x, 100.0], "size_pt": [100.0, 40.0], "fill": "#c33"})
                            .to_string(),
                    )
                    .unwrap(),
            )
            .unwrap();
            r["node"]["id"].as_str().unwrap().to_string()
        };
        let (a, b, c) = (add(100.0), add(150.0), add(300.0));
        let flat = engine.project_json().unwrap();
        let group: Value = serde_json::from_str(
            &engine
                .art_group(vec![a.clone(), b.clone()], Some("Pair".into()))
                .unwrap(),
        )
        .unwrap();
        let gid = group["node"]["id"].as_str().unwrap().to_string();
        assert_eq!(group["node"]["kind"]["type"], "group");
        assert_eq!(group["bounds_pt"], json!([100.0, 100.0, 250.0, 140.0]));
        let list: Value =
            serde_json::from_str(&engine.art_list(Some(page_id.clone())).unwrap()).unwrap();
        assert_eq!(list[1]["parent_id"], json!(gid));
        // The page's hit reports the group; isolated, its child.
        let hit = |within: Option<String>, locked: bool| -> Value {
            serde_json::from_str(
                &engine
                    .art_hit_scoped(page_id.clone(), 120.0, 120.0, 0.0, within, locked)
                    .unwrap(),
            )
            .unwrap()
        };
        assert_eq!(hit(None, false)["hits"][0]["art_id"], json!(gid));
        assert_eq!(hit(Some(gid.clone()), false)["hits"][0]["art_id"], json!(a));
        // Locked: refused with the group named, found with include_locked.
        engine.art_set_locked(gid.clone(), true).unwrap();
        assert_eq!(hit(None, false)["hits"], json!([]));
        assert_eq!(hit(None, true)["hits"][0]["art_id"], json!(gid));
        let refused = engine
            .art_transform(
                json!({"art_ids": [a], "op": {"type": "move", "dx_pt": 5.0, "dy_pt": 0.0}})
                    .to_string(),
            )
            .unwrap_err();
        assert!(
            refused.to_string().contains("“Pair” is locked"),
            "{refused}"
        );
        engine.art_set_locked(gid.clone(), false).unwrap();
        let moved: Value = serde_json::from_str(
            &engine
                .art_reparent(c.clone(), Some(gid.clone()), Some(0))
                .unwrap(),
        )
        .unwrap();
        assert_eq!(
            (moved["parent_id"].clone(), moved["index"].clone()),
            (json!(gid), json!(0))
        );
        let ungrouped: Value =
            serde_json::from_str(&engine.art_ungroup(gid.clone()).unwrap()).unwrap();
        assert_eq!(ungrouped.as_array().unwrap().len(), 3);
        // Ungroup, move, unlock, lock and group.
        for _ in 0..5 {
            engine.undo().unwrap();
        }
        let undone: Value = serde_json::from_str(&engine.project_json().unwrap()).unwrap();
        let flat: Value = serde_json::from_str(&flat).unwrap();
        assert_eq!(undone["pages"], flat["pages"]);
        // Malformed input is an error, not a panic.
        assert!(engine.art_ungroup(b).is_err());
        assert!(engine.art_group(vec![], None).is_err());
    }
}
