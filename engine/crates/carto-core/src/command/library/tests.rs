use super::*;
use crate::art::{Appearance, Paint, hit::hit_page};
use crate::color::{ColorValue, Swatch, SwatchId};
use crate::command::{History, PasteArtwork, SetSwatch, SwatchPatch};

fn sample() -> (Project, History, ArtId, ArtId) {
    let mut p = Project::new("Trail map");
    let mut page = Page::new("Map", [300., 400.]);
    for (name, x, w, color) in [
        ("Hut", 10., 15., Color::BLACK),
        ("Reference", 60., 35., Color::rgb(31, 80, 110)),
    ] {
        let mut item = ArtNode::new(
            name,
            ArtKind::Rect {
                w,
                h: 18.,
                corner: 0.,
            },
        );
        item.appearance = Appearance::fill(Paint::solid(color));
        item.transform[4] = x;
        item.transform[5] = 30.;
        page.items.push(item);
    }
    let a = page.items[0].id;
    let b = page.items[1].id;
    p.pages = vec![page, Page::new("Key", [200., 150.])];
    (p, History::new(), a, b)
}

fn apply(p: &mut Project, h: &mut History, edit: LibraryEdit) -> LibraryResult {
    let (command, result) = EditLibrary::prepare(p, edit).unwrap();
    h.execute(p, Box::new(command)).unwrap();
    result
}

fn fill(p: &Project, id: ArtId) -> Paint {
    let ArtKind::SymbolInstance {
        symbol, overrides, ..
    } = &p.art(id).unwrap().kind
    else {
        panic!()
    };
    let items = p
        .symbol(*symbol)
        .unwrap()
        .resolve(overrides, false)
        .unwrap();
    items[0].appearance.fill_paint().unwrap().clone()
}

#[test]
fn two_pages_follow_one_definition_and_overrides_survive_undo_reopen_and_detach() {
    let (mut p, mut h, a, b) = sample();
    let to = p.pages[1].id;
    let added = apply(
        &mut p,
        &mut h,
        LibraryEdit::NewSymbol {
            name: "Cabin".into(),
            art_ids: vec![a],
        },
    );
    let id = added.definition.unwrap();
    let first = added.selection[0];
    assert_eq!(p.schema_version, 18);
    assert_eq!(p.art(first).unwrap().page_bounds(), [10., 30., 25., 48.]);
    assert_eq!(hit_page(&p.pages[0], [14., 35.], 0.)[0].art_id, first);
    let next = apply(
        &mut p,
        &mut h,
        LibraryEdit::Place {
            id,
            page_id: to,
            at_pt: [5., 15.],
        },
    )
    .selection[0];
    let edit = apply(
        &mut p,
        &mut h,
        LibraryEdit::Redefine {
            id,
            art_ids: vec![b],
        },
    );
    assert_eq!(edit.affected_pages.len(), 2);
    assert_eq!(p.art(next).unwrap().page_bounds(), [5., 15., 40., 33.]);
    assert_eq!(fill(&p, first), fill(&p, next));
    let red = Color::rgb(255, 0, 0);
    apply(
        &mut p,
        &mut h,
        LibraryEdit::Override {
            art_id: next,
            overrides: InstanceOverrides { fill: Some(red) },
        },
    );
    let before = p.pages.clone();
    apply(
        &mut p,
        &mut h,
        LibraryEdit::SetFill {
            id,
            fill: Color::BLACK,
        },
    );
    assert_eq!(fill(&p, first), Paint::solid(Color::BLACK));
    assert_eq!(fill(&p, next), Paint::solid(red));
    h.undo(&mut p).unwrap();
    assert_eq!(p.pages, before);
    assert_ne!(fill(&p, first), Paint::solid(Color::BLACK));
    h.redo(&mut p).unwrap();
    let saved = p.to_json().unwrap();
    assert_eq!(Project::from_json(&saved).unwrap(), p);
    let schema = crate::schema::project();
    let validator = jsonschema::validator_for(&serde_json::to_value(schema).unwrap()).unwrap();
    let mut json: serde_json::Value = serde_json::from_str(&saved).unwrap();
    assert!(validator.is_valid(&json));
    json["schema_version"] = serde_json::json!(17);
    assert!(!validator.is_valid(&json));
    assert!(Project::from_json(&json.to_string()).is_err());
    let before = p.clone();
    assert!(
        EditLibrary::prepare(
            &p,
            LibraryEdit::Remove {
                id,
                replacement: None,
                detach: false
            }
        )
        .is_err()
    );
    assert_eq!(p, before);
    apply(
        &mut p,
        &mut h,
        LibraryEdit::Remove {
            id,
            replacement: None,
            detach: true,
        },
    );
    assert_eq!(p.schema_version, 6);
    let ArtKind::Group { children, .. } = &p.art(next).unwrap().kind else {
        panic!()
    };
    assert_eq!(
        children[0].appearance.fill_paint(),
        Some(&Paint::solid(red))
    );
    assert_ne!(children[0].id, b);
    h.undo(&mut p).unwrap();
    assert_eq!(p.pages, before.pages);
    assert_eq!(p.symbols, before.symbols);
}

#[test]
fn nested_definitions_refuse_cycles_missing_targets_locks_and_excess_depth() {
    let (mut p, mut h, mut current, _) = sample();
    let mut initial = None;
    for n in 1..=8 {
        let result = apply(
            &mut p,
            &mut h,
            LibraryEdit::NewSymbol {
                name: format!("Hut {n}"),
                art_ids: vec![current],
            },
        );
        initial.get_or_insert(result.definition.unwrap());
        current = result.selection[0];
    }
    let first = initial.unwrap();
    let error = EditLibrary::prepare(
        &p,
        LibraryEdit::Redefine {
            id: first,
            art_ids: vec![current],
        },
    )
    .unwrap_err();
    assert!(
        error.contains("itself") || error.contains("8 levels"),
        "{error}"
    );
    assert!(
        EditLibrary::prepare(
            &p,
            LibraryEdit::NewSymbol {
                name: "Too deep".into(),
                art_ids: vec![current]
            }
        )
        .unwrap_err()
        .contains("8 levels")
    );
    assert!(
        EditLibrary::prepare(
            &p,
            LibraryEdit::Relink {
                art_id: current,
                id: DefinitionId::new()
            }
        )
        .is_err()
    );
    p.art_mut(current).unwrap().locked = true;
    assert!(
        EditLibrary::prepare(
            &p,
            LibraryEdit::SetFill {
                id: first,
                fill: Color::BLACK
            }
        )
        .unwrap_err()
        .contains("locked")
    );
    p.art_mut(current).unwrap().locked = false;
    let mut data = serde_json::to_value(&p).unwrap();
    data["symbols"].as_array_mut().unwrap().remove(0);
    assert!(Project::from_json(&data.to_string()).is_err());
    apply(&mut p, &mut h, LibraryEdit::Detach { art_id: current });
    assert!(matches!(
        p.art(current).unwrap().kind,
        ArtKind::Group { .. }
    ));
    assert_eq!(Project::from_json(&p.to_json().unwrap()).unwrap(), p);
}

#[test]
fn linked_and_copied_appearances_share_swatch_resources_without_sharing_edits() {
    let (mut p, mut h, a, b) = sample();
    let ink = Swatch {
        id: SwatchId::new(),
        name: "Navy".into(),
        global: true,
        value: ColorValue::cmyk(90., 70., 30., 0.),
    };
    p.swatches.push(ink.clone());
    p.art_mut(a).unwrap().appearance = Appearance::fill(Paint::linked(ink.value.clone(), ink.id));
    let id = apply(
        &mut p,
        &mut h,
        LibraryEdit::NewStyle {
            name: "Ink".into(),
            art_id: a,
        },
    )
    .definition
    .unwrap();
    apply(
        &mut p,
        &mut h,
        LibraryEdit::ApplyStyle {
            id,
            art_ids: vec![b],
            linked: false,
        },
    );
    let symbol = apply(
        &mut p,
        &mut h,
        LibraryEdit::NewSymbol {
            name: "Hut".into(),
            art_ids: vec![a],
        },
    );
    let copied =
        ArtworkClipboard::capture(&p, &p.pages[0], &symbol.selection, "session".into()).unwrap();
    assert_eq!(copied.symbols, p.symbols);
    assert_eq!(copied.graphic_styles, p.graphic_styles);
    let paste = PasteArtwork::prepare(&p.pages[1], copied.items.clone(), true).unwrap();
    let placed = paste.roots()[0];
    h.execute(&mut p, Box::new(paste)).unwrap();
    assert_eq!(p.symbols.len(), 1);
    let value = ColorValue::cmyk(10., 20., 5., 40.);
    h.execute(
        &mut p,
        Box::new(SetSwatch::new(
            ink.id,
            SwatchPatch {
                value: Some(value.clone()),
                ..Default::default()
            },
        )),
    )
    .unwrap();
    assert_eq!(fill(&p, placed), Paint::linked(value, ink.id));
    assert!(copied.check_document(&p, "session").is_err());
    assert_eq!(Project::from_json(&p.to_json().unwrap()).unwrap(), p);
    h.undo(&mut p).unwrap();
    copied.check_document(&p, "session").unwrap();
    p.art_mut(b).unwrap().appearance = Appearance::fill(Paint::solid(Color::BLACK));
    apply(
        &mut p,
        &mut h,
        LibraryEdit::Redefine {
            id,
            art_ids: vec![b],
        },
    );
    assert_eq!(fill(&p, placed), Paint::solid(Color::BLACK));
    assert_eq!(p.art(b).unwrap().graphic_style, None);
    let replacement = apply(
        &mut p,
        &mut h,
        LibraryEdit::Duplicate {
            id,
            name: "Ink 2".into(),
        },
    )
    .definition;
    apply(
        &mut p,
        &mut h,
        LibraryEdit::Remove {
            id,
            replacement,
            detach: false,
        },
    );
    assert_eq!(p.symbols[0].items[0].graphic_style, replacement);
    assert_eq!(Project::from_json(&p.to_json().unwrap()).unwrap(), p);
}

#[test]
fn expansion_budget_is_independent_of_later_page_edits() {
    use crate::command::AddArt;
    let (mut p, mut h, a, _) = sample();
    let leaf = || {
        let mut rect = p.art(a).unwrap().clone();
        rect.id = ArtId::new();
        rect
    };
    let small = SymbolDefinition {
        id: DefinitionId::new(),
        version: 1,
        name: "Small".into(),
        items: (0..100).map(|_| leaf()).collect(),
    };
    let large = SymbolDefinition {
        id: DefinitionId::new(),
        version: 1,
        name: "Large".into(),
        items: (0..99).map(|_| instance(&small, [0., 0.])).collect(),
    };
    let id = large.id;
    let page = p.pages[1].id;
    let ordinary = leaf();
    // 10 × (99 + 99 × 100) extra nodes, plus ten stored instances.
    p.pages[1].items = (0..10).map(|_| instance(&large, [0., 0.])).collect();
    p.symbols = vec![small, large];
    p.refresh_schema_version();
    p.validate_terrain_storage().unwrap();
    h.execute(
        &mut p,
        Box::new(AddArt {
            page,
            node: ordinary,
            index: None,
        }),
    )
    .unwrap();
    assert_eq!(Project::from_json(&p.to_json().unwrap()).unwrap(), p);
    let too_many = LibraryEdit::Place {
        id,
        page_id: page,
        at_pt: [1., 1.],
    };
    assert!(
        EditLibrary::prepare(&p, too_many)
            .unwrap_err()
            .contains("limit")
    );
}

#[test]
fn ordinary_groups_across_nested_definitions_share_a_depth_limit() {
    fn wrap(mut node: ArtNode) -> ArtNode {
        for _ in 0..10 {
            node = ArtNode::new(
                "Group",
                ArtKind::Group {
                    children: vec![node],
                    clip: None,
                    mask: None,
                },
            );
        }
        node
    }
    let (mut p, _, a, _) = sample();
    let mut node = p.pages[0].items.remove(0);
    assert_eq!(node.id, a);
    for i in 1..=6 {
        let symbol = SymbolDefinition {
            id: DefinitionId::new(),
            version: 1,
            name: format!("Wrapper {i}"),
            items: vec![wrap(node)],
        };
        node = instance(&symbol, [0., 0.]);
        p.symbols.push(symbol);
    }
    p.refresh_schema_version();
    assert!(p.validate_library().unwrap_err().contains("nested groups"));
}
