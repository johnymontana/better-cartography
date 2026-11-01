//! Gradients as shadings (#875): the stops as Skia keeps them, the
//! objects written, and poppler's pixels against the raster backend's for
//! fills, strokes, alpha stops, both units and gradients in transformed
//! and isolated groups.
use carto_core::display_list::{
    Gradient, GradientKind, GradientStop, GradientUnits, Group, Item, Path, PathItem, Stroke,
};
use carto_core::style::Color;

use super::super::PdfPage;
use super::super::tests::{
    assert_poppler_matches_raster, filled, graded, list, object, page_content, square, text,
};
use super::normalized;

const RED: Color = Color::rgb(229, 57, 53);
const YELLOW: Color = Color::rgb(253, 216, 53);
const INDIGO: Color = Color::rgb(57, 73, 171);

fn stop(offset: f32, color: Color) -> GradientStop {
    GradientStop { offset, color }
}

fn rect(x: f32, y: f32, w: f32, h: f32) -> Path {
    Path::polygon(&[[x, y], [x + w, y], [x + w, y + h], [x, y + h]])
}

fn painted(path: Path, gradient: Gradient) -> Item {
    Item::Path(PathItem {
        path,
        fill: Some(graded(gradient)),
        stroke: None,
        feature: None,
    })
}

fn three_stops() -> Vec<GradientStop> {
    vec![stop(0.0, RED), stop(0.5, YELLOW), stop(1.0, INDIGO)]
}

/// A coloured base to show what a translucent gradient lets through.
fn base() -> Item {
    filled(rect(0.0, 40.0, 96.0, 16.0), Color::rgb(30, 140, 70))
}

#[test]
fn stops_are_kept_as_skia_keeps_them() {
    // Padded at both ends with the end colours.
    assert_eq!(
        normalized(&[stop(0.25, RED), stop(0.75, INDIGO)]),
        [(0.0, RED), (0.25, RED), (0.75, INDIGO), (1.0, INDIGO)]
    );
    // Clamped into prev..=1: a stop before its predecessor joins it.
    assert_eq!(
        normalized(&[
            stop(-1.0, RED),
            stop(0.6, YELLOW),
            stop(0.4, INDIGO),
            stop(2.0, RED)
        ]),
        [(0.0, RED), (0.6, YELLOW), (0.6, INDIGO), (1.0, RED)]
    );
    assert_eq!(
        normalized(&[stop(0.5, RED)]),
        [(0.0, RED), (0.5, RED), (1.0, RED)]
    );
}

#[test]
fn stops_are_a_stitching_function_and_alphas_a_luminosity_mask() {
    let pdf = text(
        &list(vec![painted(
            square(10.0),
            Gradient::linear_at_angle(0.0, three_stops()),
        )]),
        &PdfPage::trimmed([10.0, 10.0]),
    );
    // Shading 5, its two exponential functions 6 and 7 stitched by 8, its
    // pattern 9: from the box's unit square to the page, flipped.
    let shading = object(&pdf, 5);
    assert!(shading.contains("/ShadingType 2"), "{pdf}");
    assert!(shading.contains("/ColorSpace /DeviceRGB"), "{pdf}");
    assert!(shading.contains("/Coords [0 0.5 1 0.5]"), "{pdf}");
    assert!(shading.contains("/Function 8 0 R"), "{pdf}");
    assert!(object(&pdf, 6).contains("/FunctionType 2"), "{pdf}");
    assert!(object(&pdf, 6).contains("/N 1"), "{pdf}");
    let stitching = object(&pdf, 8);
    assert!(stitching.contains("/FunctionType 3"), "{pdf}");
    assert!(stitching.contains("/Functions [6 0 R 7 0 R]"), "{pdf}");
    assert!(stitching.contains("/Bounds [0.5]"), "{pdf}");
    assert!(stitching.contains("/Encode [0 1 0 1]"), "{pdf}");
    let pattern = object(&pdf, 9);
    assert!(pattern.contains("/PatternType 2"), "{pdf}");
    assert!(pattern.contains("/Shading 5 0 R"), "{pdf}");
    assert!(pattern.contains("/Matrix [10 0 0 -10 0 10]"), "{pdf}");
    assert!(
        page_content(&pdf).contains("q\n/Pattern cs\n/P9 scn\n0 0 m\n10 0 l"),
        "{pdf}"
    );
    assert!(!pdf.contains("/SMask"), "every stop is opaque: {pdf}");

    // A hard edge at 0.5: three segments, one of no length, are two
    // functions; a translucent stop adds a gray shading in a soft mask.
    let stops = vec![
        stop(0.0, RED),
        stop(0.5, YELLOW),
        stop(0.5, Color::rgba(57, 73, 171, 64)),
        stop(1.0, INDIGO),
    ];
    let pdf = text(
        &list(vec![painted(
            square(10.0),
            Gradient::radial_in_bounds(stops),
        )]),
        &PdfPage::trimmed([10.0, 10.0]),
    );
    assert!(object(&pdf, 5).contains("/ShadingType 3"), "{pdf}");
    assert!(
        object(&pdf, 5).contains("/Coords [0.5 0.5 0 0.5 0.5 0.5]"),
        "{pdf}"
    );
    assert!(object(&pdf, 8).contains("/Bounds [0.5]"), "{pdf}");
    assert!(
        object(&pdf, 7).contains("/C0 [0.22352941 0.28627452 0.67058825]"),
        "{pdf}"
    );
    assert_eq!(pdf.matches("/ShadingType 3").count(), 2, "{pdf}");
    assert!(pdf.contains("/ColorSpace /DeviceGray"), "{pdf}");
    assert!(pdf.contains("/C0 [0.2509804]"), "the stop's alpha: {pdf}");
    assert!(pdf.contains("/S /Luminosity"), "{pdf}");
    assert!(pdf.contains("/CS /DeviceGray"), "{pdf}");
    // The mask paints the alpha shading over the box's unit square.
    assert!(pdf.contains("q\n10 0 0 10 0 0 cm\n/Sh10 sh\nQ"), "{pdf}");
    assert!(
        page_content(&pdf).contains("q\n/GS15 gs\n/Pattern cs\n/P9 scn\n"),
        "{pdf}"
    );
}

#[test]
fn one_stop_and_a_degenerate_gradient_are_a_colour() {
    let half = Color::rgba(57, 73, 171, 128);
    let one = Gradient::linear_at_angle(0.0, vec![stop(0.3, half)]);
    let degenerate = Gradient {
        kind: GradientKind::Linear {
            start: [0.5, 0.5],
            end: [0.5, 0.5],
        },
        stops: vec![stop(0.0, RED), stop(1.0, INDIGO)],
        units: GradientUnits::Bounds,
    };
    let pdf = text(
        &list(vec![
            painted(square(10.0), one),
            painted(square(10.0), degenerate),
        ]),
        &PdfPage::trimmed([10.0, 10.0]),
    );
    assert!(!pdf.contains("/Shading"), "{pdf}");
    // The stop's alpha, not the paint's colour.
    assert!(
        pdf.contains("0.22352941 0.28627452 0.67058825 rg\n/GS5 gs"),
        "{pdf}"
    );
    assert!(pdf.contains("/ca 0.5019608"), "{pdf}");
    // A negative radius has no shader: the paint's colour, black.
    let negative = Gradient {
        kind: GradientKind::Radial {
            center: [0.5, 0.5],
            radius: -1.0,
        },
        ..Gradient::radial_in_bounds(three_stops())
    };
    let pdf = text(
        &list(vec![painted(square(10.0), negative)]),
        &PdfPage::trimmed([10.0, 10.0]),
    );
    assert!(page_content(&pdf).contains("0 0 0 rg\n0 0 m"), "{pdf}");
}

/// The same gradient on items with the same box shares its pattern; in
/// another box, or in a transformed group, it has its own matrix over the
/// same shading.
#[test]
fn shadings_and_patterns_are_shared() {
    let g = Gradient::linear_at_angle(90.0, three_stops());
    let mut moved = Group {
        transform: [1.0, 0.0, 0.0, 1.0, 5.0, 0.0],
        ..Default::default()
    };
    moved.push(painted(square(10.0), g.clone()));
    let pdf = text(
        &list(vec![
            painted(square(10.0), g.clone()),
            painted(square(10.0), g.clone()),
            painted(rect(0.0, 0.0, 20.0, 10.0), g),
            Item::Group(moved),
        ]),
        &PdfPage::trimmed([30.0, 30.0]),
    );
    assert_eq!(pdf.matches("/ShadingType 2").count(), 1, "{pdf}");
    assert_eq!(pdf.matches("/PatternType 2").count(), 3, "{pdf}");
    assert!(pdf.contains("/Matrix [10 0 0 -10 5 30]"), "{pdf}");
}

#[test]
fn linear_and_radial_fills_match_the_raster() {
    let dl = list(vec![
        painted(
            rect(4.0, 4.0, 40.0, 40.0),
            Gradient::linear_at_angle(30.0, three_stops()),
        ),
        painted(
            rect(52.0, 4.0, 40.0, 40.0),
            Gradient::radial_in_bounds(three_stops()),
        ),
        // A hard edge.
        painted(
            rect(4.0, 52.0, 88.0, 40.0),
            Gradient::linear_at_angle(
                0.0,
                vec![
                    stop(0.2, RED),
                    stop(0.5, YELLOW),
                    stop(0.5, INDIGO),
                    stop(0.8, RED),
                ],
            ),
        ),
    ]);
    assert_poppler_matches_raster("linear_and_radial_fills_match_the_raster", &dl, [96, 96]);
}

/// A box twice as wide as it is high: the radial gradient is an ellipse
/// and the linear one's angle follows the box.
#[test]
fn bounds_on_a_box_that_is_not_square_match_the_raster() {
    let dl = list(vec![
        painted(
            rect(4.0, 4.0, 88.0, 40.0),
            Gradient::radial_in_bounds(three_stops()),
        ),
        painted(
            rect(4.0, 52.0, 88.0, 40.0),
            Gradient::linear_at_angle(45.0, three_stops()),
        ),
    ]);
    assert_poppler_matches_raster(
        "bounds_on_a_box_that_is_not_square_match_the_raster",
        &dl,
        [96, 96],
    );
}

/// A gradient in points runs on across items, the same for each.
#[test]
fn points_units_match_the_raster() {
    let points = |kind| Gradient {
        kind,
        stops: three_stops(),
        units: GradientUnits::Points,
    };
    let linear = points(GradientKind::Linear {
        start: [0.0, 0.0],
        end: [96.0, 40.0],
    });
    let radial = points(GradientKind::Radial {
        center: [48.0, 72.0],
        radius: 30.0,
    });
    let dl = list(vec![
        painted(rect(4.0, 4.0, 40.0, 40.0), linear.clone()),
        painted(rect(52.0, 4.0, 40.0, 40.0), linear),
        painted(rect(4.0, 52.0, 40.0, 40.0), radial.clone()),
        painted(rect(52.0, 52.0, 40.0, 40.0), radial),
    ]);
    assert_poppler_matches_raster("points_units_match_the_raster", &dl, [96, 96]);
}

/// Stops with alpha over a coloured base: the colours and the alphas
/// interpolated apart, unpremultiplied, as Skia does; the paint's own
/// alpha is not applied.
#[test]
fn alpha_stops_match_the_raster() {
    let mut paint = graded(Gradient::linear_at_angle(
        0.0,
        vec![
            stop(0.0, Color::rgba(229, 57, 53, 255)),
            stop(0.5, Color::rgba(253, 216, 53, 40)),
            stop(1.0, Color::rgba(57, 73, 171, 0)),
        ],
    ));
    paint.color = Color::rgba(0, 0, 0, 10);
    let radial = Gradient::radial_in_bounds(vec![
        stop(0.0, Color::rgba(255, 255, 255, 0)),
        stop(1.0, Color::rgba(57, 73, 171, 255)),
    ]);
    let dl = list(vec![
        base(),
        Item::Path(PathItem {
            path: rect(4.0, 4.0, 88.0, 40.0),
            fill: Some(paint),
            stroke: None,
            feature: None,
        }),
        painted(rect(4.0, 48.0, 88.0, 44.0), radial),
    ]);
    assert_poppler_matches_raster("alpha_stops_match_the_raster", &dl, [96, 96]);
}

/// A gradient stroke follows the line's box, its stop alphas masked over
/// the whole width of the line; a gradient fill and a translucent stroke
/// on one item are two passes.
#[test]
fn gradient_strokes_match_the_raster() {
    let line = |path: Path, paint, width| {
        Item::Path(PathItem {
            path,
            fill: None,
            stroke: Some(Stroke {
                paint,
                ..Stroke::new(Color::BLACK, width)
            }),
            feature: None,
        })
    };
    let zigzag = Path::polyline(&[[8.0, 8.0], [30.0, 30.0], [52.0, 10.0], [88.0, 36.0]]);
    let translucent = Gradient::linear_at_angle(
        0.0,
        vec![stop(0.0, Color::rgba(229, 57, 53, 60)), stop(1.0, INDIGO)],
    );
    let dl = list(vec![
        base(),
        line(
            zigzag,
            graded(Gradient::linear_at_angle(0.0, three_stops())),
            6.0,
        ),
        line(
            Path::polyline(&[[8.0, 48.0], [88.0, 52.0]]),
            graded(translucent),
            8.0,
        ),
        Item::Path(PathItem {
            path: rect(16.0, 66.0, 64.0, 20.0),
            fill: Some(graded(Gradient::radial_in_bounds(three_stops()))),
            stroke: Some(Stroke::new(Color::rgba(0, 0, 0, 128), 4.0)),
            feature: None,
        }),
    ]);
    let pdf = text(&dl, &PdfPage::trimmed([96.0, 96.0]));
    assert!(pdf.contains("/Pattern CS\n"), "{pdf}");
    assert!(!page_content(&pdf).contains("\nB\n"), "{pdf}");
    assert_poppler_matches_raster("gradient_strokes_match_the_raster", &dl, [96, 96]);
}

/// A pattern's space is the page's, or the form's in a form XObject: a
/// gradient in a transformed group, and in an isolated (opacity) group
/// whose form starts again from the form's space, lands where the raster
/// backend draws it.
#[test]
fn gradients_in_transformed_and_isolated_groups_match_the_raster() {
    let items = || {
        vec![
            painted(
                rect(0.0, 0.0, 40.0, 30.0),
                Gradient::linear_at_angle(30.0, three_stops()),
            ),
            painted(
                rect(44.0, 0.0, 30.0, 30.0),
                Gradient {
                    kind: GradientKind::Radial {
                        center: [59.0, 15.0],
                        radius: 15.0,
                    },
                    stops: vec![
                        stop(0.0, Color::rgba(253, 216, 53, 255)),
                        stop(1.0, Color::rgba(57, 73, 171, 90)),
                    ],
                    units: GradientUnits::Points,
                },
            ),
        ]
    };
    let mut turned = Group {
        transform: [0.8, 0.6, -0.6, 0.8, 30.0, 2.0],
        ..Default::default()
    };
    turned.items = items();
    let mut faded = Group {
        opacity: 0.7,
        transform: [1.2, 0.0, 0.0, 1.2, 6.0, 52.0],
        ..Default::default()
    };
    // A transformed group inside the form: the form's space, then both.
    let mut inner = Group {
        transform: [1.0, 0.0, 0.0, 1.0, 0.0, 2.0],
        ..Default::default()
    };
    inner.items = items();
    faded.push(Item::Group(inner));
    let dl = list(vec![base(), Item::Group(turned), Item::Group(faded)]);
    let pdf = text(&dl, &PdfPage::trimmed([96.0, 96.0]));
    // The form's patterns are in the form's space: no page flip.
    assert!(pdf.contains("/Matrix [48 0 0 36 6 54.4]"), "{pdf}");
    assert_poppler_matches_raster(
        "gradients_in_transformed_and_isolated_groups_match_the_raster",
        &dl,
        [96, 96],
    );
}
