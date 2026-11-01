//! A map frame's grids (#872): replace the frame's graticules and projected
//! grids as one undo step that stores the previous list, so revert puts
//! back exactly what was there.

use super::{ChangeFacet, ChangeSet, Command, CommandError};
use crate::art::{ArtId, ArtKind, FrameGrid};
use crate::project::Project;

/// Give the frame `art_id` the grids `next` (none removes them all).
/// Refused for a node that is not a map frame, a locked node, and a list
/// that does not validate (`carto_core::art::frame_grid::validate`).
#[derive(Debug)]
pub struct SetFrameGrids {
    pub art_id: ArtId,
    pub next: Vec<FrameGrid>,
    /// The frame's grids before `apply`, once applied.
    previous: Option<Vec<FrameGrid>>,
    label: String,
}

impl SetFrameGrids {
    /// `label` is the undo step's name ("Add Frame Grid").
    pub fn new(art_id: ArtId, next: Vec<FrameGrid>, label: impl Into<String>) -> Self {
        SetFrameGrids {
            art_id,
            next,
            previous: None,
            label: label.into(),
        }
    }
}

fn grids_mut(
    project: &mut Project,
    id: ArtId,
    checked: bool,
) -> Result<&mut Vec<FrameGrid>, CommandError> {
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
        ArtKind::Frame { view, .. } => Ok(&mut view.grids),
        other => Err(CommandError::Other(format!(
            "artwork “{name}” is a {}, not a map frame",
            other.noun()
        ))),
    }
}

impl Command for SetFrameGrids {
    fn changes(&self) -> ChangeSet {
        ChangeSet::document(ChangeFacet::Page)
    }

    fn label(&self) -> String {
        self.label.clone()
    }

    fn apply(&mut self, project: &mut Project) -> Result<(), CommandError> {
        crate::art::frame_grid::validate(&self.next).map_err(|e| {
            CommandError::Other(format!("{}: {}", e.path(), e.into_art_error().message))
        })?;
        let grids = grids_mut(project, self.art_id, true)?;
        self.previous = Some(std::mem::replace(grids, self.next.clone()));
        Ok(())
    }

    fn revert(&mut self, project: &mut Project) -> Result<(), CommandError> {
        let Some(previous) = self.previous.take() else {
            return Ok(());
        };
        *grids_mut(project, self.art_id, false)? = previous;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::art::{ArtNode, FrameView, GridInterval, Page};
    use crate::command::History;

    fn project() -> (Project, ArtId) {
        let mut p = Project::new("P");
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
        (p, art)
    }

    fn grids(p: &Project, art: ArtId) -> Vec<FrameGrid> {
        let ArtKind::Frame { view, .. } = &p.art(art).unwrap().kind else {
            panic!()
        };
        view.grids.clone()
    }

    #[test]
    fn set_replace_and_clear_each_revert_exactly() {
        let (mut p, art) = project();
        let start = p.clone();
        let content = |p: &Project| serde_json::to_string(&p.pages).unwrap();
        let mut h = History::new();
        let thirty = vec![FrameGrid::graticule(GridInterval::Value(30.0))];
        h.execute(
            &mut p,
            Box::new(SetFrameGrids::new(art, thirty.clone(), "Add Frame Grid")),
        )
        .unwrap();
        assert_eq!(grids(&p, art), thirty);
        assert_eq!(h.undo_label(), Some("Add Frame Grid"));
        let one = p.clone();
        let both = vec![
            FrameGrid::graticule(GridInterval::Value(15.0)),
            FrameGrid::projected(None, GridInterval::Auto),
        ];
        h.execute(
            &mut p,
            Box::new(SetFrameGrids::new(art, both.clone(), "Change Frame Grid")),
        )
        .unwrap();
        assert_eq!(grids(&p, art), both);
        h.execute(
            &mut p,
            Box::new(SetFrameGrids::new(art, Vec::new(), "Remove Frame Grid")),
        )
        .unwrap();
        assert_eq!(content(&p), content(&start), "byte-identical when cleared");
        h.undo(&mut p).unwrap();
        assert_eq!(grids(&p, art), both);
        h.undo(&mut p).unwrap();
        assert_eq!(p.pages, one.pages);
        h.undo(&mut p).unwrap();
        assert_eq!(p.pages, start.pages);
        h.redo(&mut p).unwrap();
        assert_eq!(p.pages, one.pages);
        let changes = SetFrameGrids::new(art, Vec::new(), "x").changes();
        assert!(changes.document.contains(&ChangeFacet::Page) && changes.layers.is_empty());
    }

    #[test]
    fn a_locked_frame_another_kind_or_an_invalid_grid_is_refused_unchanged() {
        let (mut p, art) = project();
        let start = p.clone();
        let grid = vec![FrameGrid::graticule(GridInterval::Value(10.0))];
        let mut bad = SetFrameGrids::new(
            art,
            vec![FrameGrid::graticule(GridInterval::Value(-1.0))],
            "x",
        );
        let e = bad.apply(&mut p).unwrap_err().to_string();
        assert!(e.contains("/grids/0/interval"), "{e}");
        p.art_mut(art).unwrap().locked = true;
        let mut locked = SetFrameGrids::new(art, grid.clone(), "x");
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
        let mut not_frame = SetFrameGrids::new(rect_id, grid, "x");
        let e = not_frame.apply(&mut p).unwrap_err().to_string();
        assert!(e.contains("not a map frame"), "{e}");
        p.pages[0].items.pop();
        assert_eq!(p, start);
    }
}
