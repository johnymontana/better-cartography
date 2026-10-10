//! The text sample sheet: halos, text on a path, a user-chosen font,
//! tracking, alignment, two lines, OpenType features and a variable-font
//! axis. Shared by the `text_sample` example and the SVG writer's renderer
//! comparison (`svg::tests`), which includes this file by path.

// Each includer uses a part of it.
#![allow(dead_code)]

use carto_core::display_list::{
    DisplayList, Group, Halo, Item, Path, PathItem, Stroke, TextAlign, TextItem,
};
use carto_core::style::Color;

/// The sheet's size.
pub const WIDTH: u32 = 640;
pub const HEIGHT: u32 = 520;
/// The background.
pub const SEA: Color = Color::rgb(170, 205, 228);
const LAND: Color = Color::rgb(232, 224, 200);
const INK: Color = Color::rgb(30, 60, 110);

/// The families the sheet names; a machine without one of them draws a
/// fallback in its place.
pub const FAMILIES: [&str; 3] = ["Georgia", "Hoefler Text", "Skia"];

fn halo() -> Option<Halo> {
    Some(Halo {
        color: Color::WHITE,
        width: 2.0,
    })
}

fn text(s: &str, origin: [f32; 2], size: f32) -> TextItem {
    TextItem {
        halo: halo(),
        ..TextItem::new(s, origin, size, INK)
    }
}

fn family(mut t: TextItem, name: &str) -> TextItem {
    t.font.family = Some(name.into());
    t
}

fn guide(path: &Path) -> Item {
    Item::Path(PathItem {
        path: path.clone(),
        fill: None,
        stroke: Some(Stroke::new(Color::rgba(200, 40, 40, 160), 1.0)),
        feature: None,
    })
}

/// The sheet, [`WIDTH`]×[`HEIGHT`], to draw over [`SEA`].
pub fn sheet() -> DisplayList {
    let mut root = Group::default();

    // Land on the left, so halos show over both land and sea.
    root.push(Item::Path(PathItem {
        path: Path::polygon(&[
            [0.0, 0.0],
            [260.0, 0.0],
            [200.0, 180.0],
            [300.0, 340.0],
            [0.0, 520.0],
        ]),
        fill: Some(LAND.into()),
        stroke: None,
        feature: None,
    }));

    // The acceptance scene: curved along a line, white halo, chosen font,
    // two lines.
    let mut arc = Path::new();
    arc.move_to([60.0, 220.0])
        .cubic_to([140.0, 60.0], [420.0, 40.0], [580.0, 170.0]);
    root.push(guide(&arc));
    let mut curved = family(text("Mediterranean\nSea", [0.0, 0.0], 30.0), "Georgia");
    curved.font.italic = true;
    curved.tracking = 4.0;
    curved.align = TextAlign::Center;
    curved.origin = [270.0, -30.0];
    curved.path = Some(arc);
    root.push(Item::Text(curved));

    // A wavy river label, small caps, sitting just above its line.
    let mut river = Path::new();
    river
        .move_to([40.0, 300.0])
        .cubic_to([160.0, 240.0], [240.0, 360.0], [360.0, 300.0])
        .cubic_to([440.0, 260.0], [520.0, 320.0], [610.0, 290.0]);
    root.push(Item::Path(PathItem {
        path: river.clone(),
        fill: None,
        stroke: Some(Stroke::new(Color::rgb(80, 140, 200), 3.0)),
        feature: None,
    }));
    let mut label = family(text("Rhône à Lyon", [40.0, -6.0], 18.0), "Hoefler Text");
    label.font.features = vec![("smcp".into(), 1)];
    label.tracking = 2.0;
    label.path = Some(river);
    root.push(Item::Text(label));

    // Straight text: alignment around one anchor, and two lines.
    for (i, align) in [TextAlign::Start, TextAlign::Center, TextAlign::End]
        .into_iter()
        .enumerate()
    {
        let y = 380.0 + 26.0 * i as f32;
        root.push(Item::Text(TextItem {
            align,
            ..text(&format!("{align:?}"), [320.0, y], 18.0)
        }));
    }
    root.push(guide(&Path::polyline(&[[320.0, 362.0], [320.0, 440.0]])));
    root.push(Item::Text(TextItem {
        align: TextAlign::Center,
        ..text("Lake\nGeneva", [540.0, 390.0], 16.0)
    }));

    // A variable font along its weight axis (Skia is on every Mac; its
    // wght axis runs from about 0.48 to 3.2).
    for (i, wght) in [0.48_f32, 1.0, 2.0, 3.2].into_iter().enumerate() {
        let mut t = family(
            text(
                &format!("wght {wght}"),
                [24.0 + 150.0 * i as f32, 490.0],
                24.0,
            ),
            "Skia",
        );
        t.font.variations = vec![("wght".into(), wght)];
        t.halo = None;
        root.push(Item::Text(t));
    }

    DisplayList {
        root,
        ..Default::default()
    }
}
