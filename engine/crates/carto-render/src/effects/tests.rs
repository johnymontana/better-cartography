//! #885's acceptance in the renderer: a drop shadow and a blur keep their
//! physical size at 150, 300 and 600 dpi (measured against the #839
//! effect-extent tolerance), tiled renderings match one surface, the SVG
//! filter region holds the halo, and PDF samples only the effect region.
use carto_core::Project;
use carto_core::art::{
    Appearance, ArtKind, ArtNode, Effect as ArtEffect, EffectKind, Page, PageId, Paint,
};
use carto_core::color::ColorValue;
use carto_core::display_list::{DisplayList, Effect, Group, Item};
use carto_core::style::Color;
use carto_testkit::golden::Image;
use carto_testkit::tolerance;

use super::*;
use crate::page::{PageCompileOptions, compile_page};
use crate::raster::{DEFAULT_TILE, SampleDepth, render_export_tile, render_tiled};

/// The page, 200 × 200 pt.
const PAGE: f64 = 200.0;
/// The square: 72 pt a side, its top-left corner at (64, 64).
const SQUARE: [f64; 2] = [64.0, 136.0];

/// A black 72 pt square with `effects`, on a 200 pt page.
fn page_with(effects: Vec<ArtEffect>) -> (Project, PageId) {
    let mut node = ArtNode::new(
        "Square",
        ArtKind::Rect {
            w: 72.0,
            h: 72.0,
            corner: 0.0,
        },
    );
    node.transform[4] = SQUARE[0];
    node.transform[5] = SQUARE[0];
    node.appearance = Appearance::fill(Paint::solid(Color::BLACK)).with_effects(effects);
    let mut page = Page::new("Sheet", [PAGE, PAGE]);
    page.items = vec![node];
    let id = page.id;
    let mut project = Project::new("Effects");
    project.pages.push(page);
    (project, id)
}

fn compiled(effects: Vec<ArtEffect>) -> DisplayList {
    let (project, page) = page_with(effects);
    compile_page(&project, None, page, &PageCompileOptions::default()).unwrap()
}

/// #885's shadow: 6 pt right and down, blur 4 pt (σ 2 pt), black, opaque.
fn shadow() -> ArtEffect {
    ArtEffect::new(EffectKind::drop_shadow(
        6.0,
        6.0,
        4.0,
        ColorValue::rgb(Color::BLACK),
        1.0,
    ))
}

fn side(dpi: f64) -> u32 {
    (PAGE * dpi / 72.0).ceil() as u32
}

/// `dl` at `dpi` on white, tiles of `tile` pixels.
fn render(dl: &DisplayList, dpi: f64, tile: u32) -> Image {
    let n = side(dpi);
    let mut rgba = Vec::new();
    render_tiled(
        dl,
        dpi / 72.0,
        (n, n),
        Some(Color::WHITE),
        tile,
        &mut |strip| {
            rgba.extend_from_slice(&strip.rgba);
            Ok(true)
        },
    )
    .unwrap();
    Image {
        width: n,
        height: n,
        rgba,
    }
}

/// How dark pixel (x, y) is on white: 0 white, 1 black.
fn darkness(image: &Image, x: u32, y: u32) -> f64 {
    let at = (y as usize * image.width as usize + x as usize) * 4;
    1.0 - f64::from(image.rgba[at]) / 255.0
}

/// [`tolerance::effect_extent`] of an effect `expected_pt` long measured
/// as `measured_px` at `dpi`, asserted, and printed for the record.
fn extent(expected_pt: f64, measured_px: f64, dpi: f64, what: &str) {
    let report = tolerance::effect_extent(expected_pt, measured_px, dpi);
    eprintln!("{what}: {report}");
    report.assert(what);
}

/// A falling edge along a row (`horizontal`) or a column at `across`, in
/// pixels, scanned from pixel `from` (on the edge's plateau) to `to` (past
/// its tail): where it falls to half the plateau, between pixel centres
/// linearly, and its width 2σ, from the standard deviation of the
/// profile's derivative (the line spread function), less the variance of
/// the pixels' own area sampling (1/12 px²).
///
/// 2σ is measured as a moment, not as the 15.9 %–84.1 % width: the two are
/// equal for an exact Gaussian, but Skia's CPU blur is three box blurs,
/// whose quantile width is about 3 % wider than their 2σ.
fn falling_edge(image: &Image, horizontal: bool, across: u32, from: u32, to: u32) -> (f64, f64) {
    let at = |i: u32| {
        if horizontal {
            darkness(image, i, across)
        } else {
            darkness(image, across, i)
        }
    };
    let plateau = at(from);
    assert!(plateau > 0.5, "no plateau at {from}: {plateau}");
    let profile: Vec<f64> = (from..=to).map(|i| at(i) / plateau).collect();
    let half = profile
        .windows(2)
        .position(|w| w[0] >= 0.5 && w[1] < 0.5)
        .map(|i| {
            let (a, b) = (profile[i], profile[i + 1]);
            f64::from(from) + i as f64 + 0.5 + (a - 0.5) / (a - b)
        })
        .expect("the edge falls to half its plateau");
    let (mut m0, mut m1, mut m2) = (0.0, 0.0, 0.0);
    for (i, w) in profile.windows(2).enumerate() {
        // Between pixel centres i and i + 1: the boundary of pixel i.
        let x = f64::from(from) + i as f64 + 1.0;
        let slope = w[0] - w[1];
        m0 += slope;
        m1 += slope * x;
        m2 += slope * x * x;
    }
    let mean = m1 / m0;
    let variance = m2 / m0 - mean * mean - 1.0 / 12.0;
    (half, 2.0 * variance.sqrt())
}

#[test]
fn a_drop_shadow_keeps_its_offset_and_blur_at_every_dpi() {
    let dl = compiled(vec![shadow()]);
    for dpi in [150.0, 300.0, 600.0] {
        let scale = dpi / 72.0;
        let px = |pt: f64| (pt * scale) as u32;
        let image = render(&dl, dpi, DEFAULT_TILE);
        // The shadow spans 70–142 pt on both axes. Along the row (column)
        // at 138 pt, just past the square's bottom (right) edge at 136 pt,
        // it is a whole edge: a plateau in the middle at 106 pt falling
        // off at 142 pt, 6 pt past the square's edge, over 2σ = 4 pt.
        let edge = SQUARE[1] * scale;
        for horizontal in [true, false] {
            let axis = if horizontal { "dx" } else { "dy" };
            let (half, width) = falling_edge(&image, horizontal, px(138.0), px(106.0), px(170.0));
            extent(
                6.0,
                half - edge,
                dpi,
                &format!("drop shadow {axis} at {dpi} dpi"),
            );
            extent(
                4.0,
                width,
                dpi,
                &format!("drop shadow blur along {axis} at {dpi} dpi"),
            );
        }
        // The shadow draws under the square, which stays black, and above
        // and left of the square there is none.
        assert!(darkness(&image, px(100.0), px(100.0)) > 0.99);
        assert!(darkness(&image, px(60.0), px(100.0)) < 0.01);
        assert!(darkness(&image, px(100.0), px(60.0)) < 0.01);
    }
}

#[test]
fn a_blur_keeps_its_radius_at_every_dpi_and_a_disabled_effect_draws_nothing() {
    let dl = compiled(vec![ArtEffect::new(EffectKind::blur(4.0))]);
    for dpi in [150.0, 300.0, 600.0] {
        let scale = dpi / 72.0;
        let px = |pt: f64| (pt * scale) as u32;
        let image = render(&dl, dpi, DEFAULT_TILE);
        // The square's right edge, at 136 pt, blurred over 2σ = 4 pt.
        let (half, width) = falling_edge(&image, true, px(100.0), px(100.0), px(160.0));
        extent(
            0.0,
            half - SQUARE[1] * scale,
            dpi,
            &format!("blur edge at {dpi} dpi"),
        );
        extent(4.0, width, dpi, &format!("blur radius at {dpi} dpi"));
    }
    // Disabled, the effects compile to nothing: the plain square's list.
    let off = compiled(vec![
        shadow().with_enabled(false),
        ArtEffect::new(EffectKind::blur(4.0)).with_enabled(false),
    ]);
    assert_eq!(off.root, compiled(Vec::new()).root);
}

#[test]
fn the_cpu_blur_keeps_sigma_to_an_eighth_of_a_pixel() {
    // Skia's CPU blur, given the σ `cpu_sigma` picks, has the standard
    // deviation asked for, from its Gaussian kernel at 1 px to its box
    // blurs at 60 px; given σ as it is, it would be up to 6 % narrow.
    for sigma in [
        1.0_f32, 1.5, 1.9, 2.0, 2.3, 2.7, 3.3, 4.17, 5.7, 6.0, 7.1, 8.33, 12.5, 16.67, 21.3, 33.3,
        60.0,
    ] {
        let square = Item::Path(carto_core::display_list::PathItem {
            // Far past the image on every side but its right edge at 400.
            path: carto_core::display_list::Path::polygon(&[
                [-2000.0, -2000.0],
                [400.0, -2000.0],
                [400.0, 2800.0],
                [-2000.0, 2800.0],
            ]),
            fill: Some(Color::BLACK.into()),
            stroke: None,
            feature: None,
        });
        let mut dl = DisplayList::default();
        dl.root.items.push(Item::Group(Group {
            effects: vec![Effect::Blur { sigma }],
            items: vec![square],
            ..Group::default()
        }));
        let image = render_px(&dl, 800);
        let (half, width) = falling_edge(&image, true, 400, 150, 799);
        assert!((half - 400.0).abs() < 0.1, "σ {sigma}: edge at {half}");
        let measured = width / 2.0;
        assert!(
            (measured - f64::from(sigma)).abs() <= 0.125,
            "σ {sigma}: measured {measured}"
        );
    }
}

/// `dl` at one pixel a point, `n` pixels square, on white.
fn render_px(dl: &DisplayList, n: u32) -> Image {
    let mut rgba = Vec::new();
    render_tiled(
        dl,
        1.0,
        (n, n),
        Some(Color::WHITE),
        DEFAULT_TILE,
        &mut |strip| {
            rgba.extend_from_slice(&strip.rgba);
            Ok(true)
        },
    )
    .unwrap();
    Image {
        width: n,
        height: n,
        rgba,
    }
}

#[test]
fn the_page_compiler_wraps_the_node_so_effects_are_in_page_points() {
    let blur = ArtEffect::new(EffectKind::blur(2.0));
    let dl = compiled(vec![shadow(), blur]);
    let Item::Group(wrapper) = &dl.root.items[0] else {
        panic!("{:?}", dl.root.items[0]);
    };
    assert!(
        !wrapper.is_transformed(),
        "the effects' space is the page's"
    );
    assert_eq!(
        wrapper.effects,
        [
            Effect::DropShadow {
                offset: [6.0, 6.0],
                sigma: 2.0,
                color: Color::BLACK,
            },
            Effect::Blur { sigma: 1.0 },
        ]
    );
    let Item::Group(node) = &wrapper.items[0] else {
        panic!("{:?}", wrapper.items[0]);
    };
    assert_eq!(node.name.as_deref(), Some("Square"));
    assert!(node.effects.is_empty());
    // A rotated node's shadow still falls down and right on the page.
    let (mut project, page) = page_with(vec![shadow()]);
    let node = &mut project.pages[0].items[0];
    let (c, s) = (0.6_f64, 0.8_f64);
    node.transform = [c, s, -s, c, 100.0, 40.0];
    let dl = compile_page(&project, None, page, &PageCompileOptions::default()).unwrap();
    let Item::Group(wrapper) = &dl.root.items[0] else {
        unreachable!()
    };
    assert!(!wrapper.is_transformed());
    assert!(matches!(
        wrapper.effects[0],
        Effect::DropShadow {
            offset: [6.0, 6.0],
            ..
        }
    ));
}

#[test]
fn tiled_renderings_match_one_surface_without_seams() {
    let dl = compiled(vec![shadow(), ArtEffect::new(EffectKind::blur(3.0))]);
    let dpi = 300.0;
    let whole = render(&dl, dpi, DEFAULT_TILE);
    // 64-pixel tiles cut through the square, the shadow and the halo.
    let tiled = render(&dl, dpi, 64);
    tolerance::raster(&whole, &tiled).assert("64 px strip tiles against one surface");
    // The export tiles of a map or page export, drawn one by one.
    let n = whole.width;
    let control = carto_terrain::TerrainReadControl::new(64 << 20).unwrap();
    let mut rgba = vec![0u8; whole.rgba.len()];
    let scale = dpi / 72.0;
    for ty in (0..n).step_by(64) {
        for tx in (0..n).step_by(64) {
            let (w, h) = (64.min(n - tx), 64.min(n - ty));
            let tile = render_export_tile(
                &dl,
                [tx, ty, w, h],
                [scale, scale],
                Some(Color::WHITE),
                SampleDepth::Eight,
                &control,
            )
            .unwrap();
            for row in 0..h {
                let src = (row * w * 4) as usize;
                let dst = (((ty + row) * n + tx) * 4) as usize;
                rgba[dst..dst + (w * 4) as usize]
                    .copy_from_slice(&tile.rgba[src..src + (w * 4) as usize]);
            }
        }
    }
    let exported = Image {
        width: n,
        height: n,
        rgba,
    };
    tolerance::raster(&whole, &exported).assert("64 px export tiles against one surface");
    // And the halo is there in the tiles: right of the square, inside the
    // shadow, it is dark.
    let at = (100.0 * scale) as u32;
    let x = (139.0 * scale) as u32;
    assert!(darkness(&exported, x, at) > 0.5);
}

/// The value of attribute `name` of the first `<filter` in `svg`.
fn filter_attr(svg: &str, name: &str) -> f64 {
    let filter = &svg[svg.find("<filter").unwrap()..];
    let filter = &filter[..filter.find('>').unwrap()];
    let key = format!(" {name}=\"");
    let rest = &filter[filter.find(&key).unwrap() + key.len()..];
    rest[..rest.find('"').unwrap()].parse().unwrap()
}

#[test]
fn the_svg_filter_region_holds_the_halo() {
    let dl = compiled(vec![shadow(), ArtEffect::new(EffectKind::blur(3.0))]);
    let svg = crate::svg::write_svg_page(&dl, [PAGE, PAGE], None, &crate::SvgOptions::default())
        .unwrap()
        .svg;
    assert_eq!(svg.matches("<filter").count(), 1, "{svg}");
    assert!(svg.contains("filterUnits=\"userSpaceOnUse\""), "{svg}");
    assert!(
        svg.contains("color-interpolation-filters=\"sRGB\""),
        "{svg}"
    );
    assert!(svg.contains("filter=\"url(#effect)\""), "{svg}");
    for primitive in [
        "<feGaussianBlur in=\"SourceGraphic\" stdDeviation=\"2\"",
        "<feOffset in=\"effect-1-blur\" dx=\"6\" dy=\"6\"",
        "<feFlood flood-color=\"#000000\" flood-opacity=\"1\"",
        "operator=\"in\"",
        "<feMergeNode in=\"SourceGraphic\"/>",
        "<feGaussianBlur in=\"effect-1\" stdDeviation=\"1.5\"",
    ] {
        assert!(svg.contains(primitive), "{primitive} in {svg}");
    }
    // The square spans 64–136 pt; the shadow reaches 3σ = 6 pt past its
    // copy at 70–142 pt, the blur 4.5 pt past that, on the side away from
    // the offset too.
    let (x, y) = (filter_attr(&svg, "x"), filter_attr(&svg, "y"));
    let (w, h) = (filter_attr(&svg, "width"), filter_attr(&svg, "height"));
    for (from, size) in [(x, w), (y, h)] {
        assert!(from <= 64.0 - 4.5, "{from}: {svg}");
        assert!(from + size >= 142.0 + 6.0 + 4.5, "{from} + {size}: {svg}");
    }
}

#[test]
fn pdf_compositor_reports_only_the_shadow_region_at_the_output_dpi() {
    let dl = compiled(vec![shadow()]);
    for dpi in [150, 300, 600] {
        let resolution = f64::from(dpi);
        let regions = crate::pdf::effect_regions(&dl, [PAGE; 2], resolution).unwrap();
        assert_eq!(regions.len(), 1);
        assert_eq!(regions[0].dpi, resolution);
        assert!(regions[0].bounds_pt[0] > 40. && regions[0].bounds_pt[2] < 160.);
        let pdf = crate::pdf::write_pdf_page(
            &dl,
            &crate::pdf::PdfPage::trimmed([PAGE; 2]),
            &crate::pdf::PdfOptions {
                effect_dpi: resolution,
                ..Default::default()
            },
        )
        .unwrap();
        // Cairo preserves the effect tile's fractional page position at
        // the selected resolution. Splash resamples at a rounded offset.
        if let Some(actual) = crate::pdf::tests::cairo("localized-shadow", &pdf, dpi) {
            let png = render(&dl, resolution, DEFAULT_TILE);
            assert_eq!((actual.width, actual.height), (png.width, png.width));
            let dssim =
                carto_testkit::golden::dssim(&png.rgba, &actual.rgba, actual.width, actual.height);
            eprintln!("localized-shadow at {dpi} dpi: DSSIM {dssim:e}");
            assert!(dssim < carto_testkit::golden::THRESHOLD);
        }
    }
    let off = compiled(vec![shadow().with_enabled(false)]);
    assert!(
        crate::pdf::effect_regions(&off, [200., 200.], 300.)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn content_bounds_follow_strokes_transforms_clips_and_effects() {
    let square = |stroke: Option<f32>| {
        Item::Path(carto_core::display_list::PathItem {
            path: carto_core::display_list::Path::polygon(&[
                [0.0, 0.0],
                [10.0, 0.0],
                [10.0, 10.0],
                [0.0, 10.0],
            ]),
            fill: Some(Color::BLACK.into()),
            stroke: stroke.map(|width| carto_core::display_list::Stroke::new(Color::BLACK, width)),
            feature: None,
        })
    };
    assert_eq!(
        content_bounds(&[square(None)]),
        Some([0.0, 0.0, 10.0, 10.0])
    );
    assert_eq!(
        content_bounds(&[square(Some(1.0))]),
        Some([-2.0, -2.0, 12.0, 12.0])
    );
    let moved = Group {
        transform: [2.0, 0.0, 0.0, 2.0, 5.0, 5.0],
        effects: vec![Effect::Blur { sigma: 1.0 }],
        items: vec![square(None)],
        ..Group::default()
    };
    // Blurred in its own space by 3, then doubled and moved.
    assert_eq!(
        content_bounds(&[Item::Group(moved)]),
        Some([-1.0, -1.0, 31.0, 31.0])
    );
    assert_eq!(content_bounds(&[]), None);
}

/// The canvas draws effects through the same `raster::draw_group_with` on
/// Metal, where Skia's blur is a true Gaussian: the shadow has the same
/// offset and blur as the CPU raster's, and the two images match.
#[test]
fn metal_draws_a_drop_shadow_like_the_cpu_raster() {
    use crate::ViewTransform;
    use crate::metal::MetalRenderer;
    use crate::metal::offscreen::Offscreen;
    let Some(gpu) = Offscreen::for_test("metal_draws_a_drop_shadow_like_the_cpu_raster") else {
        return;
    };
    let dl = compiled(vec![shadow()]);
    let dpi = 300.0;
    let scale = dpi / 72.0;
    let n = side(dpi);
    let texture = gpu.texture(n, n);
    let target = gpu.target(&texture);
    let mut renderer = unsafe { MetalRenderer::new(target.device, target.queue) }.unwrap();
    let view = ViewTransform {
        scale,
        translate: [0.0, 0.0],
    };
    unsafe { renderer.render(&target, &dl, Some(Color::WHITE), view) }.unwrap();
    let on_gpu = Image {
        width: n,
        height: n,
        rgba: gpu.read_rgba(&texture),
    };
    let px = |pt: f64| (pt * scale) as u32;
    for horizontal in [true, false] {
        let (half, width) = falling_edge(&on_gpu, horizontal, px(138.0), px(106.0), px(170.0));
        extent(
            6.0,
            half - SQUARE[1] * scale,
            dpi,
            "drop shadow offset on Metal at 300 dpi",
        );
        extent(4.0, width, dpi, "drop shadow blur on Metal at 300 dpi");
    }
    let on_cpu = render(&dl, dpi, DEFAULT_TILE);
    tolerance::raster(&on_cpu, &on_gpu).assert("Metal against the CPU raster");
}

/// A display list recorded into a Skia picture (as the map canvas caches
/// its scenes) has no device pixels yet, so its blur is not sized to any:
/// replayed at 300 dpi, the shadow is where and about as soft as the one
/// drawn directly.
#[test]
fn a_recorded_picture_replays_the_shadow_at_the_replay_scale() {
    use skia_safe::{AlphaType, ColorType, ImageInfo, PictureRecorder, Rect, surfaces};
    let dl = compiled(vec![shadow()]);
    let mut recorder = PictureRecorder::new();
    let canvas = recorder.begin_recording(Rect::new(0.0, 0.0, PAGE as f32, PAGE as f32), false);
    crate::raster::draw(canvas, &dl, Some(Color::WHITE));
    let picture = recorder.finish_recording_as_picture(None).unwrap();
    let dpi = 300.0;
    let scale = dpi / 72.0;
    let n = side(dpi);
    let info = ImageInfo::new(
        (n as i32, n as i32),
        ColorType::RGBA8888,
        AlphaType::Premul,
        None,
    );
    let mut surface = surfaces::raster(&info, None, None).unwrap();
    surface.canvas().scale((scale as f32, scale as f32));
    surface.canvas().draw_picture(&picture, None, None);
    let mut rgba = vec![0u8; n as usize * n as usize * 4];
    assert!(surface.read_pixels(&info, &mut rgba, n as usize * 4, (0, 0)));
    let replayed = Image {
        width: n,
        height: n,
        rgba,
    };
    let px = |pt: f64| (pt * scale) as u32;
    let (half, _) = falling_edge(&replayed, true, px(138.0), px(106.0), px(170.0));
    extent(
        6.0,
        half - SQUARE[1] * scale,
        dpi,
        "drop shadow offset replayed from a picture at 300 dpi",
    );
    let direct = render(&dl, dpi, DEFAULT_TILE);
    tolerance::raster(&direct, &replayed).assert("a replayed picture against direct drawing");
}

mod edge_lights;
