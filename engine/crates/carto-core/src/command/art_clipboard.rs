//! Paste a forest atomically. References may point forward across roots,
//! so a sequence of AddArt edits cannot validate these one at a time.
use super::{ChangeFacet, ChangeSet, Command, CommandError};
use crate::Project;
use crate::art::{ArtId, ArtKind, ArtNode, Page, PageId, group, text_style, validate_pages};
use std::collections::BTreeMap;

#[derive(Debug)]
pub struct PasteArtwork {
    page: PageId,
    items: Vec<ArtNode>,
    frames: BTreeMap<ArtId, Option<ArtId>>,
    in_place: bool,
}

impl PasteArtwork {
    pub fn prepare(page: &Page, items: Vec<ArtNode>, in_place: bool) -> Result<Self, CommandError> {
        if items.is_empty() {
            return Err(CommandError::Other("No artwork to paste.".into()));
        }
        let mut selection = Page::new("Clipboard", page.size_pt);
        selection.items = items;
        let (mut copy, ids) = selection
            .duplicate_with_targets(page.name.clone(), Some(page))
            .map_err(CommandError::Other)?;
        let frames = group::all_nodes(&selection.items)
            .into_iter()
            .filter(|node| matches!(node.kind, ArtKind::Frame { .. }))
            .map(|node| (node.id, Some(ids[&node.id])))
            .collect();
        if !in_place {
            for root in &mut copy.items {
                root.transform[4] += 12.0;
                root.transform[5] += 12.0;
            }
        }
        Ok(Self {
            page: page.id,
            items: copy.items,
            frames,
            in_place,
        })
    }

    pub fn roots(&self) -> Vec<ArtId> {
        self.items.iter().map(|node| node.id).collect()
    }

    pub fn frames(&self) -> &BTreeMap<ArtId, Option<ArtId>> {
        &self.frames
    }
}

impl Command for PasteArtwork {
    fn changes(&self) -> ChangeSet {
        ChangeSet::document(ChangeFacet::Page)
    }

    fn label(&self) -> String {
        if self.in_place {
            "Paste in Place"
        } else {
            "Paste Artwork"
        }
        .into()
    }

    fn apply(&mut self, project: &mut Project) -> Result<(), CommandError> {
        crate::art::terrain_frame::check_insert(project, &self.items)?;
        let index = project
            .page_index(self.page)
            .ok_or_else(|| CommandError::Other("The destination page is gone.".into()))?;
        let start = project.pages[index].items.len();
        project.pages[index]
            .items
            .extend(self.items.iter().cloned());
        let result = validate_pages(&project.pages)
            .and_then(|()| crate::color::validate_links(&project.pages, &project.swatches))
            .and_then(|()| {
                text_style::validate_text_style_links(&project.pages, &project.text_styles)
            });
        let result = result.and_then(|()| project.validate_library());
        if let Err(message) = result {
            project.pages[index].items.truncate(start);
            return Err(CommandError::Other(message));
        }
        project.refresh_schema_version();
        Ok(())
    }

    fn revert(&mut self, project: &mut Project) -> Result<(), CommandError> {
        let page = project
            .page_mut(self.page)
            .ok_or_else(|| CommandError::Other("The destination page is gone.".into()))?;
        if !page.items.ends_with(&self.items) {
            return Err(CommandError::Other("The pasted artwork changed.".into()));
        }
        page.items.truncate(page.items.len() - self.items.len());
        project.refresh_schema_version();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::art::{
        Appearance, FrameView, Paint, ScaleBarStyle, ScaleLabelFormat, ScaleUnits,
        clipboard::ArtworkClipboard,
    };
    use crate::color::{ColorValue, Swatch, SwatchId};
    use crate::command::History;

    fn rect() -> ArtNode {
        ArtNode::new(
            "Card",
            ArtKind::Rect {
                w: 20.,
                h: 30.,
                corner: 0.,
            },
        )
    }

    fn fixture() -> (Project, ArtId, ArtId) {
        let mut child = rect();
        child.transform[4] = 3.;
        let clip = child.id;
        let mut group = ArtNode::new(
            "Group",
            ArtKind::Group {
                children: vec![child, rect()],
                clip: Some(clip),
                mask: None,
            },
        );
        group.transform = [0., 1., -1., 0., 60., 30.];
        let id = group.id;
        let mut p = Project::new("Clipboard");
        let mut page = Page::new("Source", [150., 120.]);
        page.items.push(group);
        p.pages = vec![page, Page::new("Destination", [200., 200.])];
        (p, id, clip)
    }

    #[test]
    fn paste_in_place_remaps_group_and_clip_once_and_undo_restores_the_tree() {
        let (mut p, group, clip) = fixture();
        let original = p.pages.clone();
        let copied =
            ArtworkClipboard::capture(&p, &p.pages[0], &[clip, group, group], "doc".into())
                .unwrap();
        assert_eq!(copied.items, p.pages[0].items);
        let paste = PasteArtwork::prepare(&p.pages[1], copied.items, true).unwrap();
        let mut h = History::new();
        h.execute(&mut p, Box::new(paste)).unwrap();
        let root = &p.pages[1].items[0];
        assert_ne!(root.id, group);
        assert_eq!(root.transform, p.pages[0].items[0].transform);
        let ArtKind::Group {
            children,
            clip: Some(target),
            ..
        } = &root.kind
        else {
            panic!()
        };
        assert_eq!(*target, children[0].id);
        assert_ne!(*target, clip);
        let pasted = Project::from_json(&p.to_json().unwrap()).unwrap();
        assert_eq!(pasted, p);
        h.undo(&mut p).unwrap();
        assert_eq!(p.pages, original);
        h.redo(&mut p).unwrap();
        assert_eq!(p.pages, pasted.pages);
    }

    #[test]
    fn copy_uses_world_coordinates_and_cut_requires_the_unchanged_unlocked_selection() {
        let (mut p, group, clip) = fixture();
        let single = ArtworkClipboard::capture(&p, &p.pages[0], &[clip], "doc".into()).unwrap();
        assert_eq!(single.items[0].transform, [0., 1., -1., 0., 60., 33.]);
        assert!(
            single.check_cut(&p).is_err(),
            "cannot remove the clip alone"
        );
        let paste = PasteArtwork::prepare(&p.pages[1], single.items, false).unwrap();
        let mut h = History::new();
        h.execute(&mut p, Box::new(paste)).unwrap();
        assert_eq!(p.pages[1].items[0].transform, [0., 1., -1., 0., 72., 45.]);
        let copied = ArtworkClipboard::capture(&p, &p.pages[0], &[group], "doc".into()).unwrap();
        copied.check_cut(&p).unwrap();
        p.art_mut(clip).unwrap().locked = true;
        let locked = ArtworkClipboard::capture(&p, &p.pages[0], &[group], "doc".into()).unwrap();
        assert!(locked.check_cut(&p).unwrap_err().contains("locked"));
        p.art_mut(clip).unwrap().locked = false;
        h.undo(&mut p).unwrap();
        assert!(copied.check_cut(&p).is_err(), "the revision changed");
        assert!(copied.check_document(&p, "replacement").is_err());
    }

    #[test]
    fn copied_furniture_keeps_a_local_frame_or_follows_its_copy_even_when_stacked_first() {
        let (mut p, _, _) = fixture();
        let frame = ArtNode::new(
            "Map",
            ArtKind::Frame {
                w: 100.,
                h: 100.,
                view: FrameView::fixed([0., 0.], 25_000.),
                clip: true,
            },
        );
        let bar = ArtNode::new(
            "Scale",
            ArtKind::ScaleBar {
                frame: frame.id,
                units: ScaleUnits::default(),
                segments: 4,
                length_hint_pt: 60.,
                style: ScaleBarStyle::default(),
                label_format: ScaleLabelFormat {
                    font: crate::art::FontSpec::new("Helvetica", 8.),
                    show_note: true,
                },
            },
        );
        let ids = [frame.id, bar.id];
        p.pages[0].items = vec![bar, frame];
        let both = ArtworkClipboard::capture(&p, &p.pages[0], &ids, "doc".into()).unwrap();
        let lone = vec![both.items[0].clone()];
        assert!(PasteArtwork::prepare(&p.pages[1], lone.clone(), true).is_err());
        let local = PasteArtwork::prepare(&p.pages[0], lone, true).unwrap();
        assert_eq!(local.items[0].kind.linked_frame(), Some(ids[0]));
        let mut paste = PasteArtwork::prepare(&p.pages[1], both.items, true).unwrap();
        paste.apply(&mut p).unwrap();
        let new = &p.pages[1].items;
        assert_eq!(new[0].kind.linked_frame(), Some(new[1].id));
        assert_ne!(new[1].id, ids[0]);
    }

    #[test]
    fn changed_definitions_and_invalid_artwork_are_refused_without_inserting_anything() {
        let (mut p, _, child) = fixture();
        let swatch = Swatch {
            id: SwatchId::new(),
            name: "Ink".into(),
            global: true,
            value: ColorValue::cmyk(0., 0., 0., 100.),
        };
        p.art_mut(child).unwrap().appearance =
            Appearance::fill(Paint::linked(swatch.value.clone(), swatch.id));
        p.swatches.push(swatch);
        let mut payload =
            ArtworkClipboard::capture(&p, &p.pages[0], &[child], "doc".into()).unwrap();
        assert_eq!(payload.swatches, p.swatches);
        p.swatches[0].value = ColorValue::cmyk(1., 2., 3., 4.);
        assert!(payload.check_document(&p, "doc").is_err());
        payload.items.push(payload.items[0].clone());
        let before = p.clone();
        assert!(PasteArtwork::prepare(&p.pages[1], payload.items, true).is_err());
        assert_eq!(p, before);
    }
}
