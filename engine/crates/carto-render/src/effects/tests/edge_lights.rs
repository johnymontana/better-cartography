//! A synthetic coastal polygon and lake compiled through the map-layer slot.
use super::*;
use crate::scene::{Fragment, Viewport, assemble};
use carto_core::art::effects::EdgeLight;
use carto_core::display_list::{BlendMode, FillRule, Path, PathItem};
use carto_core::{Bbox, Crs, Layer, VectorSource};

fn coastal_map(effect: ArtEffect, land: Color) -> DisplayList {
    let mut coast = Path::polygon(&[
        [48.0, 22.0],
        [108.0, 25.0],
        [137.0, 14.0],
        [177.0, 49.0],
        [180.0, 127.0],
        [159.0, 167.0],
        [115.0, 157.0],
        [72.0, 181.0],
        [48.0, 142.0],
    ]);
    coast.fill_rule = FillRule::EvenOdd;
    coast.add_ring(&[[96.0, 64.0], [120.0, 66.0], [120.0, 123.0], [95.0, 126.0]]);
    let path = Item::Path(PathItem {
        path: coast,
        fill: Some(land.into()),
        stroke: None,
        feature: None,
    });
    let mut layer = Layer::vector(
        "Coast and lake",
        VectorSource::Table {
            table: "land".into(),
            geometry_column: "geom".into(),
            crs: Crs::WGS84,
            derived: None,
        },
        Default::default(),
    );
    layer.effects.push(effect);
    let mut project = Project::new("Coast");
    project.replace_layers(vec![Layer::group("Atlas", vec![layer])]);
    let vp = Viewport::fit(Bbox::new(0.0, 0.0, PAGE, PAGE), PAGE as u32, PAGE as u32);
    assemble(&project, &vp, false, None, Vec::new(), &mut |_| {
        Some(Fragment {
            items: vec![path.clone()],
            ..Default::default()
        })
    })
}

fn light() -> EdgeLight {
    EdgeLight {
        size_pt: 14.4,
        choke: 2.0 / 3.0,
        color: ColorValue::rgb(Color::BLACK),
        opacity: 1.0,
        blend: BlendMode::Normal,
    }
}

#[test]
fn coastline_and_lake_keep_glow_extent_at_every_dpi_and_tile_boundary() {
    let dl = coastal_map(ArtEffect::new(EffectKind::InnerGlow(light())), Color::WHITE);
    for dpi in [150.0, 300.0, 600.0] {
        let scale = dpi / 72.0;
        let px = |pt: f64| (pt * scale) as u32;
        let full = render(&dl, dpi, side(dpi));
        let tiled = render(&dl, dpi, 128);
        tolerance::raster(&full, &tiled).assert("inner glow across 128-pixel tiles");
        for (shore, name) in [(48.0, "coast"), (120.0, "lake")] {
            let (centre, softness) =
                falling_edge(&full, true, px(88.0), px(shore + 0.6), px(shore + 22.0));
            extent(
                9.6,
                centre - shore * scale,
                dpi,
                &format!("{name} glow choke at {dpi} dpi"),
            );
            extent(
                4.8,
                softness,
                dpi,
                &format!("{name} glow softness at {dpi} dpi"),
            );
            assert_eq!(
                darkness(&full, px(shore - 3.0), px(88.0)),
                0.0,
                "water at {name}"
            );
        }
    }
}

fn svg_pixels(dl: &DisplayList) -> Image {
    use resvg::{tiny_skia, usvg};
    let svg = crate::svg::write_svg_page(dl, [PAGE, PAGE], Some(Color::WHITE), &Default::default())
        .unwrap()
        .svg;
    let tree = usvg::Tree::from_str(&svg, &usvg::Options::default()).unwrap();
    let scale = PAGE as f32 / tree.size().width();
    let mut pixmap = tiny_skia::Pixmap::new(PAGE as u32, PAGE as u32).unwrap();
    pixmap.fill(tiny_skia::Color::WHITE);
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    Image {
        width: pixmap.width(),
        height: pixmap.height(),
        rgba: pixmap.take(),
    }
}

fn pixel(image: &Image, x: u32, y: u32) -> [u8; 4] {
    let at = ((y * image.width + x) * 4) as usize;
    image.rgba[at..at + 4].try_into().unwrap()
}

#[test]
fn inner_shadow_and_glows_preserve_translucent_interiors_and_svg_equivalents() {
    let land = Color {
        r: 95,
        g: 130,
        b: 174,
        a: 125,
    };
    let paint = EdgeLight {
        size_pt: 6.0,
        choke: 1.0,
        color: ColorValue::rgb(Color::rgb(255, 156, 96)),
        opacity: 0.9,
        blend: BlendMode::Multiply,
    };
    for kind in [
        EffectKind::InnerGlow(paint.clone()),
        EffectKind::OuterGlow(paint.clone()),
        EffectKind::InnerShadow {
            dx_pt: 7.0,
            dy_pt: -2.0,
            light: paint.clone(),
        },
    ] {
        let outside = matches!(kind, EffectKind::OuterGlow(_));
        let shifted = matches!(kind, EffectKind::InnerShadow { .. });
        let normal = match &kind {
            EffectKind::InnerGlow(p) => Some(EffectKind::InnerGlow(EdgeLight {
                blend: BlendMode::Normal,
                ..p.clone()
            })),
            _ => None,
        };
        let effect = ArtEffect::new(kind);
        let enabled = coastal_map(effect.clone(), land);
        let disabled = coastal_map(effect.with_enabled(false), land);
        let full = render(&enabled, 72.0, 200);
        let plain = render(&disabled, 72.0, 200);
        let svg = svg_pixels(&enabled);
        tolerance::raster(&full, &svg).assert("SVG edge colour and coverage against Skia");
        for map in [&full, &svg] {
            // Far from edges, neither water nor translucent land acquires a tint.
            for (x, y) in [(110, 89), (78, 100), (22, 80)] {
                for (a, b) in pixel(map, x, y).into_iter().zip(pixel(&plain, x, y)) {
                    assert!(a.abs_diff(b) <= 2, "at {x},{y}: {a} compared to {b}");
                }
            }
        }
        assert_eq!(
            pixel(&full, 44, 88) != pixel(&plain, 44, 88),
            outside,
            "outer glow reaches sea"
        );
        assert_eq!(
            pixel(&full, 58, 88) != pixel(&plain, 58, 88),
            shifted,
            "offset shadow reaches further inland"
        );
        if let Some(kind) = normal {
            let normal = render(&coastal_map(ArtEffect::new(kind), land), 72.0, 200);
            assert_ne!(
                pixel(&full, 50, 88),
                pixel(&normal, 50, 88),
                "multiply changes the tint on land"
            );
        }
        if !outside {
            let a = crate::raster::render_rgba(&enabled, PAGE as u32, PAGE as u32, None).unwrap();
            let b = crate::raster::render_rgba(&disabled, PAGE as u32, PAGE as u32, None).unwrap();
            assert!(
                a.chunks_exact(4)
                    .zip(b.chunks_exact(4))
                    .all(|(a, b)| a[3].abs_diff(b[3]) <= 1),
                "inner effect changed translucent coastline or lake alpha"
            );
        }
        assert_ne!(full.rgba, plain.rgba);
        assert!(crate::pdf::check(&disabled).is_ok());
        let svg = crate::svg::write_svg_page(&disabled, [PAGE, PAGE], None, &Default::default())
            .unwrap()
            .svg;
        assert!(!svg.contains("<filter"));
    }
}

#[test]
fn metal_coastline_and_disabled_output_match_the_cpu_at_300_dpi() {
    use crate::ViewTransform;
    use crate::metal::{MetalRenderer, offscreen::Offscreen};
    let Some(gpu) =
        Offscreen::for_test("metal_coastline_and_disabled_output_match_the_cpu_at_300_dpi")
    else {
        return;
    };
    let dpi = 300.0;
    let n = side(dpi);
    let texture = gpu.texture(n, n);
    let target = gpu.target(&texture);
    let mut renderer = unsafe { MetalRenderer::new(target.device, target.queue) }.unwrap();
    let view = ViewTransform {
        scale: dpi / 72.0,
        translate: [0.0, 0.0],
    };
    let glow = ArtEffect::new(EffectKind::InnerGlow(light()));
    for enabled in [true, false] {
        let dl = coastal_map(glow.clone().with_enabled(enabled), Color::WHITE);
        unsafe { renderer.render(&target, &dl, Some(Color::WHITE), view) }.unwrap();
        let actual = Image {
            width: n,
            height: n,
            rgba: gpu.read_rgba(&texture),
        };
        tolerance::raster(&render(&dl, dpi, n), &actual)
            .assert("Metal coastline compared with CPU");
        if enabled {
            let scale = view.scale;
            let (centre, _) = falling_edge(
                &actual,
                true,
                (88.0 * scale) as u32,
                (48.6 * scale) as u32,
                (70.0 * scale) as u32,
            );
            extent(9.6, centre - 48.0 * scale, dpi, "coastline choke on Metal");
        }
    }
}

#[test]
fn svg_preserves_effects_of_an_otherwise_unstyled_root_group() {
    let mut dl = compiled(vec![]);
    dl.root.effects =
        carto_core::art::effects::ir_effects(&[ArtEffect::new(EffectKind::OuterGlow(light()))]);
    let svg = crate::svg::write_svg_page(&dl, [PAGE, PAGE], None, &Default::default())
        .unwrap()
        .svg;
    assert!(svg.contains("<filter") && svg.contains("filter=\"url(#"));
}

#[test]
fn parent_clip_cuts_the_outer_halo_in_svg_and_tiled_raster() {
    let mut dl = coastal_map(
        ArtEffect::new(EffectKind::OuterGlow(EdgeLight {
            size_pt: 12.0,
            choke: 1.0,
            ..light()
        })),
        Color::WHITE,
    );
    // The coast starts at x=48, its halo at x=36. Clip the parent group at
    // x=42, so only six points of the halo can be seen.
    dl.root.clip = Some(Path::polygon(&[
        [42.0, 0.0],
        [190.0, 0.0],
        [190.0, 190.0],
        [42.0, 190.0],
    ]));
    // Chrome 152.0.7977.83, the emitted SVG at 200 × 200 CSS pixels and device
    // scale 1. This independent raster matched the complete untiled Skia image.
    let reference = carto_testkit::golden::read_png(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/golden/coast-glow-clip.svg.png"),
    )
    .unwrap();
    let tiled = render(&dl, 72.0, 32);
    tolerance::raster(&reference, &tiled).assert("Chrome SVG and tiled hard outer glow");
    tolerance::raster(&reference, &render(&dl, 72.0, side(72.0)))
        .assert("Chrome SVG and full hard outer glow");
    let svg = svg_pixels(&dl);
    // resvg samples a half-open 2r morphology window. At this resolution its
    // last device pixel differs on diagonal edges. Compare the straight clipped
    // shore precisely, and check the complete exterior of the parent clip.
    for y in 0..svg.height {
        for x in 0..svg.width {
            if !(42..190).contains(&x)
                || y >= 190
                || ((34..64).contains(&x) && (52..130).contains(&y))
            {
                assert_eq!(
                    pixel(&svg, x, y),
                    pixel(&reference, x, y),
                    "clip at {x},{y}"
                );
            }
        }
    }
    for image in [&reference, &svg, &tiled] {
        assert!(darkness(image, 44, 88) > 0.98);
        assert_eq!(darkness(image, 39, 88), 0.0);
        assert_eq!(darkness(image, 62, 88), 0.0);
    }
}
