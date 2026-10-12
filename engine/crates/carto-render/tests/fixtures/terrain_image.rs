//! Small backend-neutral terrain-image handoff for future PDF consumers.
//! No DEM reader or terrain executor is available to the consumer: these exact
//! RGBA8 unpremultiplied sRGB pixels and editable vector paths are the contract.
use carto_core::{
    display_list::{DisplayList, Group, ImageItem, Item, Path, PathItem, Stroke},
    style::Color,
};

pub const SIZE: [u32; 2] = [64, 48];

pub fn scene() -> DisplayList {
    let mut rgba = Vec::new();
    for y in 0..4 {
        for x in 0..4 {
            rgba.extend_from_slice(match (x < 2, y < 2) {
                (true, true) => &[255, 0, 0, 128],
                (false, true) => &[0, 0, 255, 255],
                (true, false) => &[0, 0, 0, 0],
                (false, false) => &[128, 128, 128, 255],
            });
        }
    }
    let mut clip = Path::polyline(&[[8., 8.], [56., 8.], [56., 40.], [8., 40.]]);
    clip.close();
    let relief = Group {
        id: Some("terrain-relief".into()),
        name: Some("Relief image".into()),
        opacity: 0.5,
        clip: Some(clip),
        items: vec![Item::Image(ImageItem {
            width: 4,
            height: 4,
            rgba: rgba.into(),
            dest: [8., 8., 48., 32.],
        })],
        ..Default::default()
    };
    let overlay = Group {
        id: Some("contour-overlay".into()),
        name: Some("Editable contour".into()),
        items: vec![Item::Path(PathItem {
            path: Path::polyline(&[[4., 32.], [60., 32.]]),
            fill: None,
            stroke: Some(Stroke::new(Color::BLACK, 2.)),
            feature: None,
        })],
        ..Default::default()
    };
    DisplayList {
        root: Group {
            items: vec![Item::Group(relief), Item::Group(overlay)],
            ..Default::default()
        },
        ..Default::default()
    }
}
