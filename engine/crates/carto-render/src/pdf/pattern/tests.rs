//! Patterns as tiling patterns (#875): the objects written, the matrix
//! from the pattern's space, and poppler's pixels against the raster
//! backend's for a scaled, translucent pattern in transformed and isolated
//! groups.
use std::sync::Arc;

use carto_core::display_list::{
    Gradient, GradientStop, Group, ImageData, Item, Paint, Path, PathItem, Pattern, PatternOrigin,
    Stroke,
};
use carto_core::style::Color;

use super::super::PdfPage;
use super::super::tests::{
    assert_poppler_matches_raster, filled, graded, list, object, page_content, pixel,
    poppler_and_raster, square, text,
};

/// A 4 × 3 tile: four colours in quarters, one corner pixel transparent
/// and one half transparent, so the tile's orientation, its alpha and its
/// nearest sampling all show.
fn tile() -> Arc<ImageData> {
    let mut rgba = Vec::new();
    for y in 0..3 {
        for x in 0..4 {
            let mut p = match (x < 2, y < 2) {
                (true, true) => [229, 57, 53, 255],
                (false, true) => [253, 216, 53, 255],
                (true, false) => [57, 73, 171, 255],
                (false, false) => [30, 140, 70, 255],
            };
            if (x, y) == (3, 2) {
                p[3] = 0;
            }
            if (x, y) == (0, 0) {
                p[3] = 128;
            }
            rgba.extend_from_slice(&p);
        }
    }
    Arc::new(ImageData {
        width: 4,
        height: 3,
        rgba: Arc::new(rgba),
    })
}

/// The scene's pattern paint: white with the layer's opacity as alpha.
fn patterned(image: &Arc<ImageData>, scale: f32, alpha: u8) -> Paint {
    Paint {
        tagged: None,
        overprint: false,
        color: Color::WHITE.with_alpha(alpha),
        gradient: None,
        pattern: Some(Pattern {
            image: image.clone(),
            scale,
            origin: PatternOrigin::Page,
        }),
    }
}

fn fill(path: Path, paint: Paint) -> Item {
    Item::Path(PathItem {
        path,
        fill: Some(paint),
        stroke: None,
        feature: None,
    })
}

fn rect(x: f32, y: f32, w: f32, h: f32) -> Path {
    Path::polygon(&[[x, y], [x + w, y], [x + w, y + h], [x, y + h]])
}

/// A coloured base for what a translucent pattern lets through.
fn base() -> Item {
    filled(rect(0.0, 0.0, 96.0, 20.0), Color::rgb(120, 60, 160))
}

#[test]
fn a_pattern_is_a_coloured_tiling_pattern_of_its_tile_not_interpolated() {
    let image = tile();
    let dl = list(vec![
        fill(square(10.0), patterned(&image, 2.0, 255)),
        fill(square(10.0), patterned(&image, 2.0, 255)),
        fill(square(10.0), patterned(&image, 2.0, 128)),
    ]);
    let pdf = text(&dl, &PdfPage::trimmed([20.0, 20.0]));
    // The tile image 5 and its soft mask 6, the pattern 7, shared by both
    // opaque squares and the translucent one.
    assert!(object(&pdf, 5).contains("/Subtype /Image"), "{pdf}");
    assert!(object(&pdf, 5).contains("/Interpolate false"), "{pdf}");
    assert!(object(&pdf, 5).contains("/SMask 6 0 R"), "{pdf}");
    assert!(object(&pdf, 6).contains("/Interpolate false"), "{pdf}");
    let pattern = object(&pdf, 7);
    assert!(pattern.contains("/PatternType 1"), "{pdf}");
    assert!(pattern.contains("/PaintType 1"), "{pdf}");
    assert!(pattern.contains("/TilingType 1"), "{pdf}");
    assert!(pattern.contains("/BBox [0 0 4 3]"), "{pdf}");
    assert!(pattern.contains("/XStep 4"), "{pdf}");
    assert!(pattern.contains("/YStep 3"), "{pdf}");
    // Two points a pixel, from the page's flipped space.
    assert!(pattern.contains("/Matrix [2 0 0 -2 0 20]"), "{pdf}");
    assert!(pattern.contains("/Im5 5 0 R"), "{pdf}");
    // The cell: the image y down, its first row at the top.
    assert!(pattern.contains("q\n4 0 0 -3 0 3 cm\n/Im5 Do\nQ"), "{pdf}");
    assert_eq!(pdf.matches("/PatternType 1").count(), 1, "{pdf}");
    assert_eq!(pdf.matches("/Subtype /Image").count(), 2, "{pdf}");
    let content = page_content(&pdf);
    assert_eq!(
        content.matches("/Pattern cs\n/P7 scn\n").count(),
        3,
        "{pdf}"
    );
    // The layer's opacity, in its own `q … Q`.
    assert!(
        content.contains("q\n/GS8 gs\n/Pattern cs\n/P7 scn\n"),
        "{pdf}"
    );
    assert!(object(&pdf, 8).contains("/ca 0.5019608"), "{pdf}");
}

#[test]
fn a_pattern_stroke_is_set_by_scn_and_never_fill_and_stroke() {
    let image = tile();
    let dl = list(vec![Item::Path(PathItem {
        path: square(10.0),
        fill: Some(Color::BLACK.into()),
        stroke: Some(Stroke {
            paint: patterned(&image, 1.0, 255),
            ..Stroke::new(Color::BLACK, 3.0)
        }),
        feature: None,
    })]);
    let pdf = text(&dl, &PdfPage::trimmed([20.0, 20.0]));
    let content = page_content(&pdf);
    assert!(content.contains("/Pattern CS\n/P7 SCN\n"), "{pdf}");
    assert!(!content.contains("\nB\n"), "{pdf}");
    assert!(content.contains("h\nf\n"), "{pdf}");
}

/// A tile whose pixels do not form an image falls back to the paint's
/// colour, as `raster::set_paint` does; a pattern scale of 0 has no
/// inverse, and Skia draws nothing, so the PDF draws nothing either.
#[test]
fn a_broken_tile_falls_back_and_a_zero_scale_draws_nothing() {
    let broken = Arc::new(ImageData {
        width: 4,
        height: 4,
        rgba: Arc::new(vec![0; 8]),
    });
    let mut paint = patterned(&broken, 1.0, 255);
    paint.color = Color::rgb(0, 0, 255);
    let pdf = text(
        &list(vec![fill(square(10.0), paint)]),
        &PdfPage::trimmed([20.0, 20.0]),
    );
    assert!(!pdf.contains("/Pattern"), "{pdf}");
    assert!(page_content(&pdf).contains("0 0 1 rg\n0 0 m"), "{pdf}");

    let dl = list(vec![fill(square(16.0), patterned(&tile(), 0.0, 255))]);
    let pdf = text(&dl, &PdfPage::trimmed([16.0, 16.0]));
    assert!(!pdf.contains("/Pattern"), "{pdf}");
    assert!(!page_content(&pdf).contains("\nf\n"), "{pdf}");
    if let Some((pdf, raster)) = poppler_and_raster(
        "a_broken_tile_falls_back_and_a_zero_scale_draws_nothing",
        &dl,
        [16, 16],
    ) {
        assert_eq!(&raster[..4], &[255, 255, 255, 255]);
        assert_eq!(&pdf[..4], &[255, 255, 255, 255]);
    }
}

/// A pattern scaled 4 points a pixel at the layer's opacity, in a
/// translated group, over a coloured base: the cells land where the raster
/// backend puts them, translucent as it draws them; and in an isolated,
/// scaled group, where the pattern's space is the form's. Poppler
/// smooths an image enlarged less than 4 times whatever its
/// `/Interpolate` says (Splash's and Cairo's
/// `isImageInterpolationRequired`), so every tile here is drawn at 1 or at
/// 4 pixels a pixel, where it samples nearest as the raster backend does.
#[test]
fn a_scaled_translucent_pattern_in_groups_matches_the_raster() {
    let image = tile();
    let mut moved = Group {
        transform: [1.0, 0.0, 0.0, 1.0, 5.0, 7.0],
        ..Default::default()
    };
    moved.push(fill(
        rect(0.0, 0.0, 80.0, 30.0),
        patterned(&image, 4.0, 160),
    ));
    let mut faded = Group {
        opacity: 0.8,
        transform: [2.0, 0.0, 0.0, 2.0, 4.0, 44.0],
        ..Default::default()
    };
    faded.push(Item::Path(PathItem {
        path: rect(2.0, 2.0, 40.0, 20.0),
        fill: Some(patterned(&image, 0.5, 255)),
        stroke: Some(Stroke {
            paint: patterned(&image, 2.0, 200),
            ..Stroke::new(Color::BLACK, 3.0)
        }),
        feature: None,
    }));
    let dl = list(vec![base(), Item::Group(moved), Item::Group(faded)]);
    let pdf = text(&dl, &PdfPage::trimmed([96.0, 96.0]));
    assert!(pdf.contains("/Matrix [4 0 0 -4 5 89]"), "{pdf}");
    // In the form: the group's own transform, no page flip.
    assert!(pdf.contains("/Matrix [1 0 0 1 4 44]"), "{pdf}");
    assert!(pdf.contains("/Matrix [4 0 0 4 4 44]"), "{pdf}");
    assert_poppler_matches_raster(
        "a_scaled_translucent_pattern_in_groups_matches_the_raster",
        &dl,
        [96, 96],
    );
}

/// A translucent colour fill sets `/ca` at the item's level; the opaque
/// pattern or gradient stroke after it is painted as a fill clipped to the
/// line by poppler, so its pass resets `/ca` to 1 rather than inherit the
/// fill's alpha.
#[test]
fn a_pattern_stroke_after_a_translucent_fill_is_opaque() {
    let image = tile();
    let stroked = |path: Path, paint: Paint| {
        Item::Path(PathItem {
            path,
            fill: Some(Color::rgba(250, 250, 250, 60).into()),
            stroke: Some(Stroke {
                paint,
                ..Stroke::new(Color::BLACK, 6.0)
            }),
            feature: None,
        })
    };
    let gradient = Gradient::linear_at_angle(
        0.0,
        vec![
            GradientStop {
                offset: 0.0,
                color: Color::rgb(229, 57, 53),
            },
            GradientStop {
                offset: 1.0,
                color: Color::rgb(57, 73, 171),
            },
        ],
    );
    let dl = list(vec![
        base(),
        filled(rect(0.0, 48.0, 96.0, 20.0), Color::rgb(120, 60, 160)),
        stroked(rect(8.0, 6.0, 80.0, 30.0), patterned(&image, 2.0, 255)),
        stroked(rect(8.0, 50.0, 80.0, 30.0), graded(gradient)),
    ]);
    let pdf = text(&dl, &PdfPage::trimmed([96.0, 96.0]));
    assert!(pdf.contains("/ca 1"), "{pdf}");
    let test = "a_pattern_stroke_after_a_translucent_fill_is_opaque";
    assert_poppler_matches_raster(test, &dl, [96, 96]);
    // On the gradient stroke's top edge, over the purple base.
    let Some((pdf, raster)) = poppler_and_raster(test, &dl, [96, 96]) else {
        return;
    };
    let (p, r) = (pixel(&pdf, 96, 48, 50), pixel(&raster, 96, 48, 50));
    assert!(
        p.iter().zip(r).all(|(a, b)| a.abs_diff(b) <= 4),
        "poppler {p:?}, raster {r:?}"
    );
}
