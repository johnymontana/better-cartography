//! `layer.*` inspections.

use crate::capabilities::registry::{Arguments, Handler, Reply, result_json};
use crate::{Session, SessionError};

fn tree(s: &mut Session, _: &mut Arguments) -> Result<Reply, SessionError> {
    let layers = s.list_layers();
    let summary = format!("{} layer(s)", layers.len());
    Ok(Reply::value(result_json(&layers)?, summary))
}

pub(super) const HANDLERS: &[(&str, Handler)] = &[("layer.tree.list", tree)];

#[cfg(test)]
mod tests {
    use serde_json::json;

    use crate::capabilities::conformance::{self, assert_inspect_matches};
    use crate::capabilities::registry::result_json;

    #[test]
    fn layer_tree_list_matches_session() {
        let (mut s, _dir, layer) = conformance::session_with_layer();
        s.set_layer_opacity(&layer, 0.6).unwrap();
        let group = s
            .group_layers(std::slice::from_ref(&layer), "Group")
            .unwrap()
            .id;
        s.take_change_events();
        let direct = result_json(&s.list_layers()).unwrap();
        // Ids, not names, and the tree's structure.
        assert_eq!(direct[0]["id"], group);
        assert_eq!(direct[1]["id"], layer);
        assert_eq!(direct[1]["parent_id"], group);
        assert_eq!(direct[1]["depth"], 1);
        assert_eq!(direct[1]["opacity"], 0.6);
        assert_inspect_matches(&mut s, "layer.tree.list", json!({}), direct);
        conformance::assert_reads_every_argument(&mut s, "layer.tree.list", json!({}));
    }
}
