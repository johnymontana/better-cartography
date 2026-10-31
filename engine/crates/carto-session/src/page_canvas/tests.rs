//! #843 on the session: the canvas draws a page through the display list
//! the export draws, its scene summary counts and bounds what it holds, and
//! zooming from 25 % to 800 % keeps the rectangle's edges where the PNG
//! export puts them, within one device pixel.

use carto_core::art::{PT_PER_MM, PageSize};
use carto_core::style::Color;
use carto_render::metal::offscreen::Offscreen;

use super::*;
use crate::{
    JobRequest, PageExportFormat, PageExportOptions, PageSpec, PathSpec, RectSpec, Started,
};

const RED: Color = Color::rgb(0xcc, 0x33, 0x33);

/// An A4 page holding #837's acceptance rectangle (50 × 30 mm at 20/20 mm,
/// red) and, when `path`, #842's open curve: (session, page id).
fn a4_page(path: bool) -> (Session, String) {
    let mut s = Session::new("Canvas");
    let page = s
        .add_page(PageSpec {
            name: None,
            size_pt: PageSize::A4.size_pt(false),
            margins_pt: None,
            bleed_pt: Some(3.0 * PT_PER_MM),
            index: None,
        })
        .unwrap()
        .id
        .to_string();
    s.add_rect(
        &page,
        RectSpec {
            name: Some("Box".into()),
            at_pt: [20.0 * PT_PER_MM, 20.0 * PT_PER_MM],
            size_pt: [50.0 * PT_PER_MM, 30.0 * PT_PER_MM],
            corner_pt: None,
            fill: Some(RED.into()),
            stroke: None,
            stroke_width_pt: None,
            index: None,
        },
    )
    .unwrap();
    if path {
        s.add_path(
            &page,
            PathSpec {
                name: Some("Curve".into()),
                subpaths: None,
                svg_d: Some("M10 300 C40 290 60 330 90 300".into()),
                at_pt: Some([100.0, 0.0]),
                fill_rule: None,
                fill: None,
                stroke: Some(Color::rgb(0, 0, 0).into()),
                stroke_width_pt: None,
                index: None,
            },
        )
        .unwrap();
    }
    (s, page)
}

#[test]
fn the_page_scene_counts_and_bounds_what_the_canvas_draws() {
    let (s, page) = a4_page(true);
    let scene = s.page_scene(&page).unwrap();
    assert_eq!(scene.page_id.to_string(), page);
    assert_eq!(scene.size_pt, PageSize::A4.size_pt(false));
    assert_eq!((scene.item_count, scene.path_count), (2, 2));
    let [x0, y0, x1, y1] = scene.bounds_pt.unwrap();
    let mm = PT_PER_MM;
    // The rectangle's corner and the curve's control hull, in page points
    // through each node's transform (the bleed is not in the canvas list).
    assert!((x0 - 20.0 * mm).abs() < 1e-3, "{x0}");
    assert!((y0 - 20.0 * mm).abs() < 1e-3, "{y0}");
    assert!((x1 - 70.0 * mm).abs() < 1e-3, "{x1}");
    assert!((y1 - 330.0).abs() < 1e-3, "{y1}");

    // A hidden node is left out, as the export leaves it out.
    let curve = s
        .art_list(Some(&page))
        .unwrap()
        .into_iter()
        .find(|r| r.node.name == "Curve")
        .unwrap()
        .node
        .id
        .to_string();
    let mut s = s;
    s.set_art(
        &curve,
        carto_core::command::ArtPatch {
            visible: Some(false),
            ..Default::default()
        },
    )
    .unwrap();
    let scene = s.page_scene(&page).unwrap();
    assert_eq!((scene.item_count, scene.path_count), (1, 1));
    let [x0, y0, x1, y1] = scene.bounds_pt.unwrap();
    assert!((x1 - x0 - 50.0 * mm).abs() < 1e-3 && (y1 - y0 - 30.0 * mm).abs() < 1e-3);

    // A blank page draws nothing; a missing page is the structured error.
    let blank = s
        .add_page(PageSpec {
            name: None,
            size_pt: [100.0, 100.0],
            margins_pt: None,
            bleed_pt: None,
            index: None,
        })
        .unwrap()
        .id
        .to_string();
    let empty = s.page_scene(&blank).unwrap();
    assert_eq!(
        (empty.item_count, empty.path_count, empty.bounds_pt),
        (0, 0, None)
    );
    let missing = PageId::new().to_string();
    assert!(matches!(s.page_scene(&missing), Err(SessionError::PageNotFound(id)) if id == missing));
}

#[test]
fn render_page_into_texture_refuses_a_bad_zoom_offset_or_page_without_drawing() {
    let (s, page) = a4_page(false);
    // Null pointers: a refusal must come before anything touches them.
    let target = MetalTarget {
        device: std::ptr::null(),
        queue: std::ptr::null(),
        texture: std::ptr::null(),
        width: 1,
        height: 1,
    };
    for zoom in [
        0.0,
        -1.0,
        f64::NAN,
        f64::INFINITY,
        MAX_PAGE_CANVAS_ZOOM * 2.0,
    ] {
        let error = unsafe { s.render_page_into_texture(&page, &target, zoom, [0.0, 0.0]) }
            .expect_err("a bad zoom");
        assert!(
            matches!(&error, SessionError::Validation(p) if p[0].path == "/zoom"),
            "{zoom}: {error}"
        );
    }
    let error = unsafe { s.render_page_into_texture(&page, &target, 1.0, [f64::NAN, 0.0]) }
        .expect_err("a bad offset");
    assert!(matches!(&error, SessionError::Validation(p) if p[0].path == "/offset"));
    let missing = PageId::new().to_string();
    assert!(matches!(
        unsafe { s.render_page_into_texture(&missing, &target, 1.0, [0.0, 0.0]) },
        Err(SessionError::PageNotFound(_))
    ));
}

/// How the red fill's coverage of a pixel is read: on the export's white
/// paper from the green channel (255 on white, 0x33 inside); on the
/// canvas's transparent texture from the alpha channel.
#[derive(Clone, Copy)]
enum Read {
    OnWhite,
    Alpha,
}

/// The left, top, right and bottom edges of the red fill in an RGBA image
/// `width` pixels wide, measured along the row and column through
/// `centre`: the summed coverage from the image edge to the centre is how
/// far inside the centre the edge lies.
fn edges_px(rgba: &[u8], width: u32, height: u32, centre: [f64; 2], read: Read) -> [f64; 4] {
    let coverage = |x: u32, y: u32| {
        let at = ((y * width + x) * 4) as usize;
        match read {
            Read::OnWhite => {
                let g = f64::from(rgba[at + 1]);
                ((255.0 - g) / (255.0 - 51.0)).clamp(0.0, 1.0)
            }
            Read::Alpha => f64::from(rgba[at + 3]) / 255.0,
        }
    };
    let (cx, cy) = (centre[0] as u32, centre[1] as u32);
    let row = |r: std::ops::Range<u32>| r.map(|x| coverage(x, cy)).sum::<f64>();
    let column = |r: std::ops::Range<u32>| r.map(|y| coverage(cx, y)).sum::<f64>();
    [
        f64::from(cx) - row(0..cx),
        f64::from(cy) - column(0..cy),
        f64::from(cx) + row(cx..width),
        f64::from(cy) + column(cy..height),
    ]
}

/// #843's acceptance: from 25 % to 800 % the canvas puts the rectangle's
/// edges where the page guides (the trim box at `offset`, scaled by the
/// zoom) and a PNG export at the same pixels per point put them, within one
/// device pixel.
#[test]
fn the_canvas_keeps_the_rectangle_on_the_export_within_a_pixel_at_every_zoom() {
    let Some(gpu) = Offscreen::for_test(
        "the_canvas_keeps_the_rectangle_on_the_export_within_a_pixel_at_every_zoom",
    ) else {
        return;
    };
    let (s, page) = a4_page(false);
    let dir = tempfile::tempdir().unwrap();
    let mm = PT_PER_MM;
    let rect_pt = [20.0 * mm, 20.0 * mm, 70.0 * mm, 50.0 * mm];
    let centre_pt = [45.0 * mm, 35.0 * mm];
    for zoom in [0.25, 0.5, 1.0, 2.0, 4.0, 8.0] {
        // The canvas: a texture covering the rectangle with a margin, the
        // trim box's corner off the texture's by an uneven offset, as a
        // scrolled pasteboard has it.
        let offset = [
            -(15.0 * mm * zoom).round() + 0.5,
            -(15.0 * mm * zoom).round() + 0.25,
        ];
        let side = |pt: f64| (pt * zoom).ceil() as u32 + 8;
        let (w, h) = (side(70.0 * mm), side(50.0 * mm));
        let texture = gpu.texture(w, h);
        unsafe { s.render_page_into_texture(&page, &gpu.target(&texture), zoom, offset) }.unwrap();
        let canvas = gpu.read_rgba(&texture);
        let at = |p: [f64; 2]| [p[0] * zoom + offset[0], p[1] * zoom + offset[1]];
        let canvas_edges = edges_px(&canvas, w, h, at(centre_pt), Read::Alpha);
        let guides = [
            rect_pt[0] * zoom + offset[0],
            rect_pt[1] * zoom + offset[1],
            rect_pt[2] * zoom + offset[0],
            rect_pt[3] * zoom + offset[1],
        ];

        // The export at the same pixels per point (dpi = 72 × zoom), whose
        // pixel = page point × zoom.
        let dpi = 72.0 * zoom;
        let path = dir.path().join(format!("page-{zoom}.png"));
        let options = PageExportOptions {
            format: PageExportFormat::Png,
            dpi,
            ..PageExportOptions::default()
        };
        let Started::New(done) = s
            .export_page(&page, &path, &options, JobRequest::default(), &mut |_| true)
            .unwrap()
        else {
            panic!("a new export");
        };
        let (ew, eh) = (done.width_px.unwrap(), done.height_px.unwrap());
        let decoder =
            png::Decoder::new(std::io::BufReader::new(std::fs::File::open(&path).unwrap()));
        let mut reader = decoder.read_info().unwrap();
        let mut buf = vec![0; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut buf).unwrap();
        let rgba: Vec<u8> = match info.color_type {
            png::ColorType::Rgb => buf[..info.buffer_size()]
                .chunks_exact(3)
                .flat_map(|p| [p[0], p[1], p[2], 255])
                .collect(),
            png::ColorType::Rgba => buf[..info.buffer_size()].to_vec(),
            other => panic!("{other:?}"),
        };
        let export_edges = edges_px(
            &rgba,
            ew,
            eh,
            [centre_pt[0] * zoom, centre_pt[1] * zoom],
            Read::OnWhite,
        );
        for i in 0..4 {
            // The canvas's edge against the guide, and against the export
            // moved by the same offset.
            let shift = if i % 2 == 0 { offset[0] } else { offset[1] };
            let on_guide = (canvas_edges[i] - guides[i]).abs();
            let on_export = (canvas_edges[i] - (export_edges[i] + shift)).abs();
            assert!(
                on_guide <= 1.0 && on_export <= 1.0,
                "zoom {zoom}: edge {i} at {:.3} px; guide {:.3}, export {:.3}",
                canvas_edges[i],
                guides[i],
                export_edges[i] + shift
            );
        }
    }
}

/// #845: a page holding only point text compiles its text into one drawn
/// group, and the scene's path count and bounds leave the text out (they
/// summarise drawn paths).
#[test]
fn a_text_only_page_draws_one_group_and_no_paths() {
    let mut s = Session::new("Canvas");
    let page = s
        .add_page(PageSpec {
            name: None,
            size_pt: PageSize::A4.size_pt(false),
            margins_pt: None,
            bleed_pt: None,
            index: None,
        })
        .unwrap()
        .id
        .to_string();
    s.add_text(
        &page,
        crate::TextSpec {
            name: Some("Title".into()),
            at_pt: [56.0, 72.0],
            content: "Title".into(),
            font: carto_core::art::FontSpec::new("Helvetica", 24.0),
            align: None,
            tracking_pt: None,
            fill: None,
            index: None,
            frame: None,
        },
    )
    .unwrap();
    let scene = s.page_scene(&page).unwrap();
    assert_eq!((scene.item_count, scene.path_count), (1, 0));
    assert_eq!(scene.bounds_pt, None);
}

/// #844: the canvas builds a map frame offline and keeps the compiled page.
/// A frame over an XYZ basemap and a vector tile layer on a loopback
/// server makes no request when the canvas draws or summarizes it (the
/// layers warn instead); the page export fetches them. The second summary
/// of an unchanged page reuses the compiled list, and an edit rebuilds it.
#[test]
fn the_canvas_draws_map_frames_offline_and_reuses_the_compiled_page() {
    use carto_data::tiles::test_tiles;
    use carto_testkit::tiles::TileServer;
    let server = TileServer::start(|path| {
        if path.ends_with(".pbf") {
            Some(("application/x-protobuf", test_tiles::mvt()))
        } else {
            let (z, x, y) = carto_testkit::tiles::coordinates(path)?;
            Some(("image/png", carto_testkit::tiles::png(z, x, y, 256)))
        }
    });
    let mut s = Session::new("Canvas frames");
    s.set_crs("EPSG:3857").unwrap();
    s.add_tile_layer(crate::TileLayerSpec {
        name: "Basemap".into(),
        url: server.url("/{z}/{x}/{y}.png"),
        min_zoom: 0,
        max_zoom: 4,
        tile_size: 256,
        subdomains: vec![],
        attribution: None,
    })
    .unwrap();
    s.add_vector_tile_layer(crate::VectorTileSpec {
        name: "Water".into(),
        url: carto_core::TileUrl::Xyz(server.url("/{z}/{x}/{y}.pbf")),
        source_layer: "water".into(),
        min_zoom: 0,
        max_zoom: 4,
        attribution: None,
    })
    .unwrap();
    let page = s
        .add_page(PageSpec {
            name: None,
            size_pt: PageSize::A4.size_pt(false),
            margins_pt: None,
            bleed_pt: None,
            index: None,
        })
        .unwrap()
        .id
        .to_string();
    s.add_frame(
        &page,
        crate::FrameSpec {
            name: Some("World".into()),
            at_pt: Some([20.0, 20.0]),
            size_pt: Some([400.0, 400.0]),
            center: Some([0.0, 0.0]),
            scale_denominator: Some(200_000_000.0),
            rotation_deg: None,
            clip: None,
            fill: None,
            stroke: Some(Color::rgb(0, 0, 0).into()),
            stroke_width_pt: None,
            index: None,
        },
    )
    .unwrap();
    let first = s.compile_canvas_page(&page).unwrap().1;
    assert!(server.requests().is_empty(), "{:?}", server.requests());
    let warnings = first.warnings.join("\n");
    assert!(
        warnings.contains("“Basemap”: its raster is read over the network"),
        "{warnings}"
    );
    assert!(
        warnings.contains("“Water”") && warnings.contains("not cached"),
        "{warnings}"
    );
    let again = s.compile_canvas_page(&page).unwrap().1;
    assert!(Arc::ptr_eq(&first, &again), "an unchanged page is reused");
    s.page_scene(&page).unwrap();
    assert!(server.requests().is_empty());
    let job = s
        .prepare_page_export(&page, &PageExportOptions::default())
        .unwrap();
    assert!(!server.requests().is_empty(), "the export fetches");
    assert!(
        !job.display_list()
            .warnings
            .iter()
            .any(|w| w.contains("not cached") || w.contains("over the network")),
        "{:?}",
        job.display_list().warnings
    );
    // The export cached the vector tiles; the canvas draws them once its
    // page is rebuilt, which a page edit forces.
    let frame = s.art_list(None).unwrap()[0].node.id.to_string();
    s.art_transform(crate::TransformRequest {
        art_ids: vec![frame],
        op: crate::TransformOp::Move {
            dx_pt: 1.0,
            dy_pt: 0.0,
        },
        origin_pt: None,
    })
    .unwrap();
    let edited = s.compile_canvas_page(&page).unwrap().1;
    assert!(!Arc::ptr_eq(&first, &edited), "an edit rebuilds the page");
    assert!(
        !edited.warnings.iter().any(|w| w.contains("not cached")),
        "{:?}",
        edited.warnings
    );
}

/// #850: a frame CRS edit rebuilds the canvas's compiled page (the key
/// holds the project, so the frame's CRS) and leaves the other frame's
/// group exactly as it was; undo gives back the first list's frame. Skips
/// without the Natural Earth fixture.
#[test]
fn a_frame_crs_edit_rebuilds_the_canvas_page_and_leaves_the_other_frame() {
    let file = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../testdata/natural-earth/ne_110m_admin_0_countries.geojson");
    if !file.exists() || carto_data::Database::open_in_memory().is_err() {
        eprintln!(
            "skipped a_frame_crs_edit_rebuilds_the_canvas_page_and_leaves_the_other_frame: \
             run `make fixtures`"
        );
        return;
    }
    let mut s = Session::new("Canvas CRS");
    s.set_crs("EPSG:3857").unwrap();
    s.import_vector(&file, Some("countries")).unwrap();
    let page = s
        .add_page(PageSpec {
            name: None,
            size_pt: PageSize::A4.size_pt(false),
            margins_pt: None,
            bleed_pt: None,
            index: None,
        })
        .unwrap()
        .id
        .to_string();
    let mut ids = Vec::new();
    for (y, scale) in [(40.0, 10_000_000.0), (400.0, 40_000_000.0)] {
        let record = s
            .add_frame(
                &page,
                crate::FrameSpec {
                    name: None,
                    at_pt: Some([40.0, y]),
                    size_pt: Some([300.0, 300.0]),
                    center: Some([1_224_514.399, 5_942_074.072]),
                    scale_denominator: Some(scale),
                    rotation_deg: None,
                    clip: None,
                    fill: None,
                    stroke: Some(Color::rgb(0, 0, 0).into()),
                    stroke_width_pt: None,
                    index: None,
                },
            )
            .unwrap();
        ids.push(record.node.id.to_string());
    }
    let first = s.compile_canvas_page(&page).unwrap().1;
    let crs = crate::FramePatch {
        crs: Some(Some("EPSG:3035".into())),
        ..crate::FramePatch::default()
    };
    assert!(s.set_frame(&ids[0], crs).unwrap());
    let second = s.compile_canvas_page(&page).unwrap().1;
    assert!(
        !Arc::ptr_eq(&first, &second),
        "a CRS edit rebuilds the page"
    );
    assert_ne!(
        first.root.items[0], second.root.items[0],
        "the edited frame"
    );
    assert_eq!(first.root.items[1], second.root.items[1], "the other frame");
    assert_eq!(s.frame_get(&ids[0]).unwrap().crs, "EPSG:3035");
    assert_eq!(s.frame_get(&ids[1]).unwrap().crs, "EPSG:3857");
    s.undo().unwrap();
    let third = s.compile_canvas_page(&page).unwrap().1;
    assert_eq!(
        third.root.items, first.root.items,
        "undo draws the first list"
    );
}
