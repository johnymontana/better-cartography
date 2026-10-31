//! One frame override (#859): set, replace or remove how one layer differs
//! in one map frame from the shared layers, as one undo step that stores
//! the frame's previous entry for that layer, so revert puts back exactly
//! what was there (an entry, or none).

use super::{ChangeFacet, ChangeSet, Command, CommandError};
use crate::art::{ArtId, ArtKind, FrameLayerOverride};
use crate::project::{LayerId, Project};

/// Set the frame `art_id`'s override of `layer_id` to `next`; `None`, or
/// an override that sets nothing, removes it. Refused for a node that is
/// not a map frame, a locked node and a layer not in the project (except
/// to remove that layer's stale entry).
#[derive(Debug)]
pub struct SetFrameOverride {
    pub art_id: ArtId,
    pub layer_id: LayerId,
    pub next: Option<FrameLayerOverride>,
    /// The layer's entry before `apply`, once applied.
    previous: Option<Option<FrameLayerOverride>>,
    label: String,
}

impl SetFrameOverride {
    /// `label` is the undo step's name ("Hide Peaks in Frame").
    pub fn new(
        art_id: ArtId,
        layer_id: LayerId,
        next: Option<FrameLayerOverride>,
        label: impl Into<String>,
    ) -> Self {
        SetFrameOverride {
            art_id,
            layer_id,
            next: next.filter(|o| !o.is_empty()),
            previous: None,
            label: label.into(),
        }
    }
}

fn overrides_mut(
    project: &mut Project,
    id: ArtId,
    checked: bool,
) -> Result<&mut std::collections::BTreeMap<LayerId, FrameLayerOverride>, CommandError> {
    let node = project
        .art_mut(id)
        .ok_or_else(|| CommandError::Other(format!("artwork not found: {id}")))?;
    if checked && node.locked {
        return Err(CommandError::Other(format!(
            "artwork “{}” is locked",
            node.name
        )));
    }
    let name = node.name.clone();
    match &mut node.kind {
        ArtKind::Frame { view, .. } => Ok(&mut view.overrides),
        other => Err(CommandError::Other(format!(
            "artwork “{name}” is a {}, not a map frame",
            other.noun()
        ))),
    }
}

impl Command for SetFrameOverride {
    fn changes(&self) -> ChangeSet {
        ChangeSet::document(ChangeFacet::Page)
    }

    fn label(&self) -> String {
        self.label.clone()
    }

    fn apply(&mut self, project: &mut Project) -> Result<(), CommandError> {
        // Clearing the entry of a layer that is gone is allowed: it is how
        // a stale override is removed.
        let gone = project.layer(self.layer_id).is_none();
        let overrides = overrides_mut(project, self.art_id, true)?;
        if gone && (self.next.is_some() || !overrides.contains_key(&self.layer_id)) {
            return Err(CommandError::Other(format!(
                "layer not found: {}",
                self.layer_id
            )));
        }
        self.previous = Some(match self.next {
            Some(next) => overrides.insert(self.layer_id, next),
            None => overrides.remove(&self.layer_id),
        });
        Ok(())
    }

    fn revert(&mut self, project: &mut Project) -> Result<(), CommandError> {
        let Some(previous) = self.previous.take() else {
            return Ok(());
        };
        let overrides = overrides_mut(project, self.art_id, false)?;
        match previous {
            Some(o) => overrides.insert(self.layer_id, o),
            None => overrides.remove(&self.layer_id),
        };
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::art::{ArtNode, FrameView, Page};
    use crate::command::History;
    use crate::project::Layer;

    fn project() -> (Project, ArtId, LayerId) {
        let mut p = Project::new("P");
        let layer = Layer::group("g", vec![]);
        let id = layer.id;
        p.layers.push(layer);
        let mut page = Page::new("A4", [595.0, 842.0]);
        let node = ArtNode::new(
            "Map",
            ArtKind::Frame {
                w: 100.0,
                h: 100.0,
                view: FrameView::fixed([0.0, 0.0], 1e4),
                clip: true,
            },
        );
        let art = node.id;
        page.items.push(node);
        p.pages.push(page);
        (p, art, id)
    }

    fn overrides(p: &Project, art: ArtId) -> Vec<(LayerId, FrameLayerOverride)> {
        let ArtKind::Frame { view, .. } = &p.art(art).unwrap().kind else {
            panic!()
        };
        view.overrides.iter().map(|(k, v)| (*k, *v)).collect()
    }

    const HIDE: FrameLayerOverride = FrameLayerOverride {
        visible: Some(false),
        labels: None,
    };
    const NO_LABELS: FrameLayerOverride = FrameLayerOverride {
        visible: Some(false),
        labels: Some(false),
    };

    #[test]
    fn set_replace_and_clear_each_revert_exactly() {
        let (mut p, art, layer) = project();
        let start = p.clone();
        let mut h = History::new();
        h.execute(
            &mut p,
            Box::new(SetFrameOverride::new(
                art,
                layer,
                Some(HIDE),
                "Hide g in Frame",
            )),
        )
        .unwrap();
        assert_eq!(overrides(&p, art), [(layer, HIDE)]);
        assert_eq!(h.undo_label(), Some("Hide g in Frame"));
        let one = p.clone();
        h.execute(
            &mut p,
            Box::new(SetFrameOverride::new(art, layer, Some(NO_LABELS), "x")),
        )
        .unwrap();
        assert_eq!(overrides(&p, art), [(layer, NO_LABELS)]);
        // An override that sets nothing removes the entry.
        h.execute(
            &mut p,
            Box::new(SetFrameOverride::new(
                art,
                layer,
                Some(FrameLayerOverride::default()),
                "y",
            )),
        )
        .unwrap();
        assert!(overrides(&p, art).is_empty());
        let content = |p: &Project| serde_json::to_string(&p.pages).unwrap();
        assert_eq!(content(&p), content(&start), "byte-identical when cleared");
        h.undo(&mut p).unwrap();
        assert_eq!(overrides(&p, art), [(layer, NO_LABELS)]);
        h.undo(&mut p).unwrap();
        assert_eq!(p.pages, one.pages);
        h.undo(&mut p).unwrap();
        assert_eq!(p.pages, start.pages);
        h.redo(&mut p).unwrap();
        assert_eq!(p.pages, one.pages);
        let changes = SetFrameOverride::new(art, layer, None, "z").changes();
        assert!(changes.document.contains(&ChangeFacet::Page) && changes.layers.is_empty());
    }

    #[test]
    fn a_locked_frame_another_kind_or_a_missing_layer_is_refused_unchanged() {
        let (mut p, art, layer) = project();
        let start = p.clone();
        let mut missing = SetFrameOverride::new(art, LayerId::new(), Some(HIDE), "x");
        assert!(
            missing
                .apply(&mut p)
                .unwrap_err()
                .to_string()
                .contains("layer")
        );
        p.art_mut(art).unwrap().locked = true;
        let mut locked = SetFrameOverride::new(art, layer, Some(HIDE), "x");
        assert!(
            locked
                .apply(&mut p)
                .unwrap_err()
                .to_string()
                .contains("locked")
        );
        p.art_mut(art).unwrap().locked = false;
        let rect = ArtNode::new(
            "R",
            ArtKind::Rect {
                w: 1.0,
                h: 1.0,
                corner: 0.0,
            },
        );
        let rect_id = rect.id;
        p.pages[0].items.push(rect);
        let mut not_frame = SetFrameOverride::new(rect_id, layer, Some(HIDE), "x");
        let e = not_frame.apply(&mut p).unwrap_err().to_string();
        assert!(e.contains("not a map frame"), "{e}");
        p.pages[0].items.pop();
        assert_eq!(p, start);
        // A stale entry (its layer removed) can be cleared, and comes back
        // on undo.
        let gone = LayerId::new();
        let ArtKind::Frame { view, .. } = &mut p.art_mut(art).unwrap().kind else {
            panic!()
        };
        view.overrides.insert(gone, HIDE);
        let stale = p.clone();
        let mut h = History::new();
        h.execute(
            &mut p,
            Box::new(SetFrameOverride::new(art, gone, None, "x")),
        )
        .unwrap();
        assert!(overrides(&p, art).is_empty());
        h.undo(&mut p).unwrap();
        assert_eq!(p.pages, stale.pages);
    }
}
