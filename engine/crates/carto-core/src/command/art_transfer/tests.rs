use super::*;
use crate::Color;
use crate::art::surface_paint::{ArtGradient, ArtGradientStop, GradientShape, GradientSpace};
use crate::art::text_style::TextStyleKind;
use crate::command::{EditLibrary, History, LibraryEdit, PasteArtwork, SetSwatch, SwatchPatch};

fn rect(paint: Paint) -> ArtNode {
    let mut item = ArtNode::new(
        "Card",
        ArtKind::Rect {
            w: 25.,
            h: 15.,
            corner: 0.,
        },
    );
    item.appearance = Appearance::fill(paint);
    item
}

fn sample() -> (Project, ArtworkClipboard) {
    let mut p = Project::new("Trail map");
    let mut page = Page::new("Key", [200., 200.]);
    let ink = Swatch {
        id: SwatchId::new(),
        name: "Reflex Blue".into(),
        value: ColorValue::spot("Reflex Blue", 100., Color::rgb(0, 20, 150).into()),
        global: true,
    };
    let item = rect(Paint::linked(ink.value.clone(), ink.id));
    let mut id = item.id;
    page.items.push(item);
    p.pages.push(page);
    p.swatches.push(ink);
    p.refresh_schema_version();
    let mut h = History::new();
    let (cmd, _) = EditLibrary::prepare(
        &p,
        LibraryEdit::NewStyle {
            name: "Ocean".into(),
            art_id: id,
        },
    )
    .unwrap();
    h.execute(&mut p, Box::new(cmd)).unwrap();
    for name in ["Cabin", "Campsite"] {
        let (cmd, result) = EditLibrary::prepare(
            &p,
            LibraryEdit::NewSymbol {
                name: name.into(),
                art_ids: vec![id],
            },
        )
        .unwrap();
        h.execute(&mut p, Box::new(cmd)).unwrap();
        id = result.selection[0];
    }
    let copy = ArtworkClipboard::capture(&p, &p.pages[0], &[id], "source".into()).unwrap();
    (p, copy)
}

#[test]
fn nested_transfer_resolves_id_and_name_collisions_then_reuses_imports_on_repeat() {
    let (mut p, data) = sample();
    // A diverged duplicate has the same IDs and names but incompatible
    // content all the way from ink to style to nested symbols.
    let mut h = History::new();
    let other = ColorValue::spot("Reflex Blue", 100., Color::BLACK.into());
    let id = p.swatches[0].id;
    h.execute(
        &mut p,
        Box::new(SetSwatch::new(
            id,
            SwatchPatch {
                value: Some(other),
                ..Default::default()
            },
        )),
    )
    .unwrap();
    let mut before = p.clone();
    let mut first = data.clone();
    let definitions = TransferDefinitions::prepare(&p, &mut first, &BTreeMap::new()).unwrap();
    let paste = PasteArtwork::prepare(&p.pages[0], first.items, true).unwrap();
    let placed = paste.roots()[0];
    h.transaction(&mut p, paste.label(), |h, p| {
        h.execute(p, Box::new(definitions))?;
        h.execute(p, Box::new(paste))
    })
    .unwrap();
    assert_eq!(p.swatches.len(), 2);
    assert_eq!(p.swatches[1].name, "Reflex Blue 2");
    assert_eq!(p.swatches[1].value.spot_name(), Some("Reflex Blue 2"));
    assert_ne!(p.swatches[1].id, id);
    assert_eq!(p.graphic_styles[1].name, "Ocean 2");
    assert_eq!(p.symbols.len(), 4);
    assert_eq!(p.symbols[2].name, "Cabin 2");
    assert_eq!(p.symbols[3].name, "Campsite 2");
    let node = &p.symbols[2].items[0];
    assert_ne!(node.id, p.symbols[0].items[0].id);
    assert_eq!(node.graphic_style, Some(p.graphic_styles[1].id));
    assert_eq!(
        node.appearance.fill_paint(),
        Some(&Paint::linked(
            p.swatches[1].value.clone(),
            p.swatches[1].id
        ))
    );
    let mut repeat = data;
    let definitions = TransferDefinitions::prepare(&p, &mut repeat, &BTreeMap::new()).unwrap();
    assert!(definitions.is_empty());
    assert_eq!(repeat.items[0].kind, p.art(placed).unwrap().kind);
    assert_eq!(Project::from_json(&p.to_json().unwrap()).unwrap(), p);
    let pasted = p.clone();
    h.undo(&mut p).unwrap();
    before.revision = p.revision;
    assert_eq!(p, before);
    h.redo(&mut p).unwrap();
    assert_eq!(p.pages, pasted.pages);
    assert_eq!(p.symbols, pasted.symbols);
}

#[test]
fn gradient_links_remap_to_the_global_rgb_swatch_and_missing_resources_are_refused() {
    let mut source = Project::new("Colour");
    let mut page = Page::new("Key", [200., 200.]);
    let swatch = Swatch {
        id: SwatchId::new(),
        name: "Sky".into(),
        value: Color::rgb(50, 120, 170).into(),
        global: true,
    };
    let node = rect(Paint::from_surface(SurfacePaint::Gradient(ArtGradient {
        shape: GradientShape::Linear,
        units: GradientSpace::Object,
        start: [0., 0.],
        end: [1., 0.],
        stops: vec![
            ArtGradientStop {
                offset: 0.,
                color: swatch.value.clone(),
                swatch: Some(swatch.id),
            },
            ArtGradientStop {
                offset: 1.,
                color: Color::BLACK.into(),
                swatch: None,
            },
        ],
    })));
    let id = node.id;
    page.items.push(node);
    source.pages.push(page);
    source.swatches.push(swatch.clone());
    let mut data =
        ArtworkClipboard::capture(&source, &source.pages[0], &[id], "source".into()).unwrap();
    let mut target = Project::new("Press");
    target.swatches.push(Swatch {
        value: Color::BLACK.into(),
        ..swatch
    });
    let definitions = TransferDefinitions::prepare(&target, &mut data, &BTreeMap::new()).unwrap();
    let next = definitions.swatches[0].id;
    assert_ne!(next, swatch.id);
    assert_eq!(
        data.items[0]
            .appearance
            .fill_paint()
            .unwrap()
            .gradient()
            .unwrap()
            .stops[0]
            .swatch,
        Some(next)
    );
    data.swatches.clear();
    assert!(TransferDefinitions::prepare(&target, &mut data, &BTreeMap::new()).is_err());
}

#[test]
fn character_styles_are_imported_parent_first_and_names_stay_within_the_byte_limit() {
    let mut p = Project::new("Destination");
    let (_, mut data) = sample();
    let mut parent = TextStyle::new("é".repeat(128), TextStyleKind::Character);
    let mut child = TextStyle::new("Emphasis", TextStyleKind::Character);
    child.based_on = Some(parent.id);
    data.text_styles = vec![child, parent.clone()];
    parent.fill = Some(Color::BLACK.into());
    p.text_styles.push(parent);
    let defs = TransferDefinitions::prepare(&p, &mut data, &BTreeMap::new()).unwrap();
    assert_eq!(defs.text_styles.len(), 2);
    assert_eq!(defs.text_styles[0].name, format!("{} 2", "é".repeat(127)));
    assert_eq!(defs.text_styles[1].based_on, Some(defs.text_styles[0].id));
    let exact = format!("{} 2", "é".repeat(127));
    assert_eq!(
        available(&exact, std::iter::once(exact.clone())),
        format!("{} 3", "é".repeat(127))
    );
}

#[test]
fn unrelated_numbered_names_do_not_capture_a_free_name_and_exact_ids_win() {
    let list = [(1, "Hut 2"), (2, "Hut"), (3, "Cabin")];
    let matches = candidates(&list[..1], "Hut", false, |s| (s.0 == 3, s.1));
    assert!(matches.is_empty());
    let matches = candidates(&list, "Hut", true, |s| (s.0 == 3, s.1));
    assert_eq!(matches, vec![&list[2], &list[1], &list[0]]);
}

#[test]
fn frozen_pattern_keeps_credits_and_loses_live_binding_while_map_frames_are_refused() {
    use crate::art::{FrameView, FrozenSource, surface_paint::ArtPattern};
    let mut p = Project::new("Source");
    let mut page = Page::new("Map", [200., 200.]);
    let frame = ArtNode::new(
        "Map",
        ArtKind::Frame {
            w: 100.,
            h: 100.,
            view: FrameView::fixed([0., 0.], 25_000.),
            clip: true,
        },
    );
    let mut item = rect(Paint::from_surface(SurfacePaint::Pattern(ArtPattern {
        asset: "map.png".into(),
        scale: 1.,
        origin_pt: [0., 0.],
        rotation_deg: 0.,
    })));
    let frame_id = frame.id;
    let item_id = item.id;
    item.provenance = Some(Box::new(FrozenSource {
        layer: crate::LayerId::new(),
        frame: frame.id,
        snapshot: "a".repeat(64),
        key: "group".into(),
        bound: true,
        credits: vec!["Survey".into()],
    }));
    page.items = vec![frame, item];
    p.pages.push(page);
    let mut copy = ArtworkClipboard::capture(&p, &p.pages[0], &[item_id], "s".into()).unwrap();
    let names = BTreeMap::from([("map.png".into(), "map-2.png".into())]);
    let target = Project::new("Destination");
    TransferDefinitions::prepare(&target, &mut copy, &names).unwrap();
    let item = &copy.items[0];
    let source = item.provenance.as_ref().unwrap();
    assert!(!source.bound);
    assert_eq!(source.credits, ["Survey"]);
    assert_eq!(source.frame, frame_id);
    assert_eq!(
        item.appearance
            .fill_paint()
            .unwrap()
            .pattern()
            .unwrap()
            .asset,
        "map-2.png"
    );
    let mut live = ArtworkClipboard::capture(&p, &p.pages[0], &[frame_id], "s".into()).unwrap();
    assert!(
        TransferDefinitions::prepare(&target, &mut live, &names)
            .unwrap_err()
            .contains("Freeze")
    );
}
