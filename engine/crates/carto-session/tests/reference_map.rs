#[path = "../examples/support/reference_map.rs"]
mod reference_map;

use std::path::Path;

use carto_render::SvgOptions;
use carto_testkit::golden;
use reference_map::{HEIGHT, LAYERS, WIDTH};

#[test]
fn reference_world_map_matches_its_golden_and_keeps_editable_svg_layers() {
    let Some(session) = reference_map::build().unwrap() else {
        eprintln!("skipped reference world map: run `make fixtures`");
        return;
    };
    let temporary = tempfile::tempdir().unwrap();
    let path = temporary.path().join("actual.png");
    std::fs::write(&path, session.render_png(WIDTH, HEIGHT).unwrap()).unwrap();
    let actual = golden::read_png(&path).unwrap();
    golden::assert_png(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../carto-render/tests/golden"),
        "reference-world",
        &actual.rgba,
        WIDTH,
        HEIGHT,
    );
    let svg = session
        .render_svg(
            WIDTH,
            HEIGHT,
            None,
            &SvgOptions {
                illustrator: true,
                ..Default::default()
            },
        )
        .unwrap()
        .svg;
    let document = roxmltree::Document::parse(&svg).unwrap();
    let groups: Vec<_> = document
        .root_element()
        .children()
        .filter(|node| node.has_tag_name("g"))
        .collect();
    for (_, name, _) in LAYERS {
        assert_eq!(
            groups
                .iter()
                .filter(|node| {
                    node.attribute("data-name").or_else(|| node.attribute("id")) == Some(name)
                })
                .count(),
            1,
            "one geometry group for {name}"
        );
    }
    assert!(
        groups
            .iter()
            .any(|node| node.attribute("id") == Some("labels"))
    );
    let canada_text = document
        .descendants()
        .filter(|node| {
            node.has_tag_name("text")
                && node
                    .descendants()
                    .any(|child| child.text() == Some("Canada"))
        })
        .count();
    assert_eq!(canada_text, 2, "editable label fill and halo text");
    for color in ["#e8c997", "#d7b4c5", "#a9cbb8", "#b2c8df", "#e9dca6"] {
        assert!(svg.contains(color), "missing region colour {color}");
    }
    assert!(svg.contains("_x31__Seen__x26__Fl_xFC_sse"));
    assert!(
        session
            .last_render_warnings()
            .iter()
            .all(|warning| warning.contains("found no room"))
    );
}
