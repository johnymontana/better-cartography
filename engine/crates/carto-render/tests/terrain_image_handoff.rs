#[path = "fixtures/terrain_image.rs"]
mod fixture;
use carto_render::{SvgOptions, render_rgba, write_svg};

#[test]
fn terrain_image_handoff_preserves_alpha_position_names_and_editable_overlay() {
    let scene = fixture::scene();
    let [width, height] = fixture::SIZE;
    let rgba = render_rgba(&scene, width, height, None).unwrap();
    let pixel =
        |x: usize, y: usize| &rgba[(y * width as usize + x) * 4..(y * width as usize + x) * 4 + 4];
    assert_eq!(pixel(2, 2), [0, 0, 0, 0]);
    assert_eq!(pixel(16, 14), [255, 0, 0, 64]);
    assert_eq!(pixel(48, 14), [0, 0, 255, 128]);
    assert_eq!(pixel(16, 36), [0, 0, 0, 0]);
    assert_eq!(pixel(32, 32), [0, 0, 0, 255]);
    let svg = write_svg(&scene, width, height, None, &SvgOptions::default())
        .unwrap()
        .svg;
    let xml = usvg::roxmltree::Document::parse(&svg).unwrap();
    assert_eq!(
        xml.descendants()
            .filter(|n| n.has_tag_name("image"))
            .count(),
        1
    );
    let image = xml.descendants().find(|n| n.has_tag_name("image")).unwrap();
    assert_eq!(image.attribute("x"), Some("8"));
    assert_eq!(image.attribute("y"), Some("8"));
    assert_eq!(image.attribute("width"), Some("48"));
    assert_eq!(image.attribute("height"), Some("32"));
    assert!(svg.contains("Relief image") && svg.contains("Editable contour"));
    let overlay = xml
        .descendants()
        .find(|n| n.attribute("id") == Some("layer-contour-overlay"))
        .unwrap();
    assert!(overlay.descendants().any(|n| n.has_tag_name("path")));
}
