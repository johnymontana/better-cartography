//! #863's acceptance on the session: an A2 page with two map frames and an
//! A4 page with a terrain frame exported as one PDF, each page at its own
//! size with its boxes, an optional content group per frame layer, the
//! terrain an image with its alpha as a soft mask that poppler draws as
//! the PNG export does; refusals name their page and Cancel leaves no file.
use std::path::{Path, PathBuf};

use carto_core::Crs;
use carto_core::art::{PT_PER_MM, PageSize};
use carto_core::color::ColorValue;
use carto_core::display_list::{Group, ImageItem, Item};
use carto_core::terrain::*;
use carto_testkit::tolerance::Tolerance;
use serde_json::Value;

use super::tests::{pdf_tools, qpdf_check};
use super::*;
use crate::terrain::*;
use crate::{FrameSpec, JobState, PageSpec, RectSpec, TerrainSourceOwnership};

/// The committed 8 × 8 DEM of the catalog fixture pack: EPSG:3857, 250 m
/// cells over (1113000, 6448000)–(1115000, 6450000), heights in feet.
fn dem() -> PathBuf {
    carto_testkit::m5::repo_dir().join("testdata/catalog-fixtures/raster/dem-3857-ft.tif")
}
const DEM_CENTRE: [f64; 2] = [1_114_000.0, 6_449_000.0];

/// Import the DEM as terrain layer `name`, designed for 1 : `scale`.
fn import_dem(s: &mut Session, name: &str, scale: f64) -> String {
    let mut source = TerrainSourceRequest::linked(dem().to_str().unwrap());
    source.vertical_unit = Some(VerticalUnit::InternationalFeet);
    let control = carto_terrain::TerrainReadControl::new(256 << 20).unwrap();
    let prepared = s
        .snapshot_terrain_import(
            TerrainImportSpec {
                sources: vec![source],
                ownership: TerrainSourceOwnership::ManagedCopy,
                processing: TerrainGridRequest::SourceExtent {
                    crs: Crs::Epsg { code: 3857 },
                    resolution_m: 250.0,
                },
                preprocessing: initial_preprocessing(),
                map_scale_denominator: scale,
                pipeline: None,
                parent: None,
                index: None,
            },
            control,
        )
        .unwrap()
        .prepare()
        .unwrap();
    s.commit_terrain_import(prepared, name).unwrap().id
}

fn page(s: &mut Session, name: &str, size: PageSize) -> String {
    s.add_page(PageSpec {
        name: Some(name.into()),
        size_pt: size.size_pt(false),
        margins_pt: Some([15.0 * PT_PER_MM; 4]),
        bleed_pt: None,
        index: None,
    })
    .unwrap()
    .id
    .to_string()
}

fn frame(s: &mut Session, page: &str, name: &str, at_mm: [f64; 2], size_mm: [f64; 2], scale: f64) {
    s.add_frame(
        page,
        FrameSpec {
            name: Some(name.into()),
            at_pt: Some(at_mm.map(|v| v * PT_PER_MM)),
            size_pt: Some(size_mm.map(|v| v * PT_PER_MM)),
            center: Some(DEM_CENTRE),
            scale_denominator: Some(scale),
            rotation_deg: None,
            clip: None,
            fill: None,
            stroke: Some(carto_core::style::Color::BLACK.into()),
            stroke_width_pt: None,
            index: None,
        },
    )
    .unwrap();
}

/// A Web Mercator document with a square layer overlapping the DEM and the
/// DEM as terrain; an A2 page "Poster" with frames "Main" (1:200,000) and
/// "Inset" (1:2,000,000), and an A4 page "Relief" with one frame "Relief
/// map" (1:100,000), each centred on the DEM: (dir, session, page ids).
fn two_pages() -> (tempfile::TempDir, Session, [String; 2]) {
    let dir = tempfile::tempdir().unwrap();
    let square = dir.path().join("square.geojson");
    std::fs::write(
        &square,
        r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{},
        "geometry":{"type":"Polygon","coordinates":[[[10.0,49.99],[10.03,49.99],[10.03,50.01],
        [10.0,50.01],[10.0,49.99]]]}}]}"#,
    )
    .unwrap();
    let mut s = Session::new("Two pages");
    s.project.crs = Crs::Epsg { code: 3857 };
    s.import_vector(&square, Some("Square")).unwrap();
    import_dem(&mut s, "Relief", 100_000.0);
    let poster = page(&mut s, "Poster", PageSize::A2);
    frame(
        &mut s,
        &poster,
        "Main",
        [15.0, 15.0],
        [300.0, 300.0],
        200_000.0,
    );
    frame(
        &mut s,
        &poster,
        "Inset",
        [15.0, 330.0],
        [100.0, 80.0],
        2_000_000.0,
    );
    let relief = page(&mut s, "Relief", PageSize::A4);
    frame(
        &mut s,
        &relief,
        "Relief map",
        [15.0, 15.0],
        [180.0, 180.0],
        100_000.0,
    );
    (dir, s, [poster, relief])
}

#[test]
fn page_comparison_prepares_relief_without_replacing_the_canvas_or_project() {
    let (_dir, session, [_, relief]) = two_pages();
    let (page, cached) = session.compile_canvas_page(&relief).unwrap();
    let revision = session.revision();
    assert!(
        cached
            .warnings
            .iter()
            .any(|w| w.contains("requires a prepared terrain"))
    );
    let control = carto_terrain::TerrainReadControl::new(256 << 20).unwrap();
    let mut cache = crate::page_export::ComparisonTerrain::default();
    let render = |cache: &mut crate::page_export::ComparisonTerrain| {
        crate::map_export::MapPreview::layout_page(
            &session,
            page,
            true,
            400,
            480,
            &control,
            Some(cache),
        )
    };
    let preview = render(&mut cache).unwrap();
    let identities = cache.identities();
    assert_eq!(identities.len(), 1);
    let second = render(&mut cache).unwrap();
    assert_eq!(second.png(), preview.png());
    assert_eq!(cache.identities(), identities);
    let print = session
        .capture_print_job(&relief)
        .unwrap()
        .prepare(&control)
        .unwrap();
    assert_eq!(images(&print.artwork().0.root).len(), 1);
    let stopped = session.capture_print_job(&relief).unwrap();
    control.cancel();
    assert!(stopped.prepare(&control).is_err());
    assert!(render(&mut cache).is_err());
    assert!(!preview.png().unwrap().is_empty());
    assert!(preview.warnings.is_empty());
    assert!(preview.detail.is_some());
    let (_, again) = session.compile_canvas_page(&relief).unwrap();
    assert!(std::sync::Arc::ptr_eq(&cached, &again));
    assert_eq!(revision, session.revision());
}

fn pages_export(
    s: &Session,
    ids: Option<&[String]>,
    path: &Path,
    options: &PagesExportOptions,
) -> PagesExport {
    match s
        .export_pages(ids, path, options, JobRequest::default(), &mut |_| true)
        .unwrap()
    {
        Started::New(export) => export,
        Started::Existing(record) => panic!("existing {record:?}"),
    }
}

/// The images in `g`, depth first.
fn images(g: &Group) -> Vec<&ImageItem> {
    let mut out = Vec::new();
    for item in &g.items {
        match item {
            Item::Group(child) => out.extend(images(child)),
            Item::Image(i) => out.push(i),
            _ => {}
        }
    }
    out
}

/// The OCG names of `pdf`, by object number, through `qpdf --json`.
fn qpdf_ocgs(pdf: &Path) -> Vec<String> {
    let out = std::process::Command::new("qpdf")
        .arg("--json")
        .arg(pdf)
        .output()
        .unwrap();
    assert!(out.status.success());
    let json: Value = serde_json::from_slice(&out.stdout).unwrap();
    let mut ocgs: Vec<(u32, String)> = json["qpdf"][1]
        .as_object()
        .unwrap()
        .iter()
        .filter(|(_, v)| v["value"]["/Type"] == "/OCG")
        .map(|(k, v)| {
            let n = k["obj:".len()..]
                .split(' ')
                .next()
                .unwrap()
                .parse()
                .unwrap();
            let name = v["value"]["/Name"].as_str().unwrap();
            (n, name.strip_prefix("u:").unwrap_or(name).to_string())
        })
        .collect();
    ocgs.sort();
    ocgs.into_iter().map(|(_, name)| name).collect()
}

/// `pdfinfo -f 1 -l <n> -box`'s `Page <i> size:` lines, single spaced.
fn pdfinfo_sizes(pdf: &Path, pages: usize) -> Vec<String> {
    let out = std::process::Command::new("pdfinfo")
        .args(["-f", "1", "-l", &pages.to_string(), "-box"])
        .arg(pdf)
        .output()
        .unwrap();
    assert!(out.status.success());
    String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .filter(|l| l.starts_with("Page ") && l.contains(" size:"))
        .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
        .collect()
}

/// Page `n` of `pdf` rasterized by poppler's `tool` (`pdftoppm`, Splash,
/// or `pdftocairo`, Cairo) to `size` pixels.
fn poppler_page(
    tool: &str,
    pdf: &Path,
    n: usize,
    (width, height): (u32, u32),
) -> carto_testkit::golden::Image {
    let out = pdf.with_file_name(format!("page-{n}-{tool}"));
    let status = std::process::Command::new(tool)
        .args([
            "-png",
            "-singlefile",
            "-f",
            &n.to_string(),
            "-l",
            &n.to_string(),
        ])
        .args([
            "-scale-to-x",
            &width.to_string(),
            "-scale-to-y",
            &height.to_string(),
        ])
        .arg(pdf)
        .arg(&out)
        .status()
        .unwrap();
    assert!(status.success());
    let image = carto_testkit::golden::read_png(&out.with_extension("png")).unwrap();
    assert_eq!((image.width, image.height), (width, height));
    image
}

/// `image`'s pixels in `[x0, y0, x1, y1]`.
fn crop(image: &carto_testkit::golden::Image, [x0, y0, x1, y1]: [u32; 4]) -> Vec<u8> {
    let mut out = Vec::new();
    for y in y0..y1 {
        let row = (y * image.width) as usize * 4;
        out.extend_from_slice(&image.rgba[row + x0 as usize * 4..row + x1 as usize * 4]);
    }
    out
}

/// Page `page` of `pdf` (page `n`) against the page's PNG export at 150
/// dpi, poppler's raster within the golden DSSIM: the whole page through
/// Cairo, and the map inside the frame `frame_mm` (`[x0, y0, x1, y1]` on
/// the page, the terrain and the layers under it) through Splash too.
/// Splash's stroke adjustment snaps a thin line to whole pixels, so it
/// draws the frame's 1 pt neatline about 0.06 DSSIM from the same line
/// antialiased; Cairo draws it as Skia does (#943 compares text through
/// Cairo for the same reason).
fn assert_pdf_page_matches_png(s: &Session, page: &str, pdf: &Path, n: usize, frame_mm: [f64; 4]) {
    let png_path = pdf.with_file_name(format!("page-{n}-skia.png"));
    let options = PageExportOptions {
        format: PageExportFormat::Png,
        dpi: 150.0,
        ..PageExportOptions::default()
    };
    let Started::New(done) = s
        .export_page(
            page,
            &png_path,
            &options,
            JobRequest::default(),
            &mut |_| true,
        )
        .unwrap()
    else {
        panic!("existing job");
    };
    let size = (done.width_px.unwrap(), done.height_px.unwrap());
    let reference = carto_testkit::golden::read_png(&png_path).unwrap();
    let bound = Tolerance::RasterDssim.bound();
    let cairo = poppler_page("pdftocairo", pdf, n, size);
    let score = carto_testkit::golden::dssim(&reference.rgba, &cairo.rgba, size.0, size.1);
    eprintln!("page {n}: pdftocairo vs PNG at 150 dpi, DSSIM {score:e} (bound {bound})");
    assert!(
        score <= bound,
        "page {n} through Cairo: DSSIM {score} > {bound}"
    );
    // Inside the neatline, by 2 pt.
    let px = |mm: f64, inset: f64| ((mm * PT_PER_MM + inset) * 150.0 / 72.0).round() as u32;
    let window = [
        px(frame_mm[0], 2.0),
        px(frame_mm[1], 2.0),
        px(frame_mm[2], -2.0),
        px(frame_mm[3], -2.0),
    ];
    let (w, h) = (window[2] - window[0], window[3] - window[1]);
    let splash = poppler_page("pdftoppm", pdf, n, size);
    let score =
        carto_testkit::golden::dssim(&crop(&reference, window), &crop(&splash, window), w, h);
    eprintln!("page {n}: pdftoppm vs PNG inside the frame, DSSIM {score:e} (bound {bound})");
    assert!(
        score <= bound,
        "page {n} through Splash: DSSIM {score} > {bound}"
    );
}

/// The acceptance on a fixture that needs no fetched data: two pages of
/// their own sizes in one file, an OCG per frame layer named after the
/// frame, the terrain of every frame rendered at 300 dpi where it is (an
/// image with a soft mask, centred on the frame as the DEM is), and the
/// same list drawn as PNG; through poppler and qpdf where installed.
#[test]
fn pages_export_one_pdf_with_each_page_its_size_and_frame_layers() {
    let (dir, s, [poster, relief]) = two_pages();
    let job = s
        .prepare_pages_export(None, &PagesExportOptions::default())
        .unwrap();
    let lists: Vec<_> = job.display_lists().collect();
    assert_eq!(lists.len(), 2);
    // The relief frame's terrain: 2000 m at 1:100,000 is 20 mm, 236 pixels
    // at 300 dpi, one more on every side; centred where the DEM is, the
    // box's centre (90, 90) mm from its corner.
    let relief_images = images(&lists[1].root);
    assert_eq!(relief_images.len(), 1, "{relief_images:?}");
    let terrain = relief_images[0];
    for side in [terrain.width, terrain.height] {
        assert!((236..=240).contains(&side), "{side}");
    }
    let [x, y, w, h] = terrain.dest;
    let centre_pt = 90.0 * PT_PER_MM as f32;
    assert!((x + w / 2.0 - centre_pt).abs() < 0.5, "{:?}", terrain.dest);
    assert!((y + h / 2.0 - centre_pt).abs() < 0.5, "{:?}", terrain.dest);
    assert!((w - 20.0 * PT_PER_MM as f32).abs() < 1.0, "{w}");
    // Every frame of the poster draws it too, and no frame warns that its
    // terrain was not prepared.
    assert_eq!(images(&lists[0].root).len(), 2);
    for list in &lists {
        assert!(
            !list.warnings.iter().any(|w| w.contains("prepared terrain")),
            "{:?}",
            list.warnings
        );
    }

    let pdf = dir.path().join("two.pdf");
    let done = pages_export(&s, None, &pdf, &PagesExportOptions::default());
    assert_eq!(done.format, PageExportFormat::Pdf);
    let ids: Vec<String> = done.pages.iter().map(|p| p.page_id.to_string()).collect();
    assert_eq!(ids, [poster.clone(), relief.clone()]);
    assert_eq!(done.pages[0].size_pt, PageSize::A2.size_pt(false));
    assert_eq!(done.pages[1].size_pt, PageSize::A4.size_pt(false));
    assert_eq!(
        done.pages[0].layers,
        [
            "Main / Square",
            "Main / Relief",
            "Inset / Square",
            "Inset / Relief"
        ]
    );
    assert_eq!(
        done.pages[1].layers,
        ["Relief map / Square", "Relief map / Relief"]
    );
    let job = s.job_record(&done.job_id).unwrap();
    assert_eq!(job.state, JobState::Completed);
    assert_eq!(job.operation_id.as_deref(), Some("export.pages.run"));
    let bytes = std::fs::read(&pdf).unwrap();
    let text = String::from_utf8_lossy(&bytes);
    assert!(text.contains("/Count 2"), "two pages");
    assert_eq!(text.matches("/Type /OCG").count(), 6);
    // Three terrain images, each at its own pixel size, its transparent
    // margin a soft mask.
    assert_eq!(text.matches("/Subtype /Image").count(), 6, "with masks");
    assert_eq!(text.matches("/SMask ").count(), 3);
    assert!(text.contains("/Title (Two pages)"));
    // Written again, the same bytes.
    let again = dir.path().join("again.pdf");
    pages_export(&s, None, &again, &PagesExportOptions::default());
    assert_eq!(std::fs::read(&again).unwrap(), bytes);

    let test = "pages_export_one_pdf_with_each_page_its_size_and_frame_layers";
    if !pdf_tools(test) {
        return;
    }
    qpdf_check(&pdf);
    assert_eq!(
        pdfinfo_sizes(&pdf, 2),
        [
            "Page 1 size: 1190.55 x 1683.78 pts (A2)",
            "Page 2 size: 595.276 x 841.89 pts (A4)"
        ]
    );
    let names: Vec<String> = done.pages.iter().flat_map(|p| p.layers.clone()).collect();
    assert_eq!(qpdf_ocgs(&pdf), names);
    assert_pdf_page_matches_png(&s, &relief, &pdf, 2, [15.0, 15.0, 195.0, 195.0]);
}

/// No pages, an empty list, a page listed twice and a page that does not
/// exist are refused before any job; what the PDF cannot encode names its
/// page; the pages go in the order asked; Cancel leaves no file and an
/// existing one untouched.
#[test]
fn a_refused_page_names_itself_and_cancel_leaves_no_file() {
    let (dir, mut s, [poster, relief]) = two_pages();
    let pdf = dir.path().join("out.pdf");
    let options = PagesExportOptions::default();
    let refused = |s: &Session, ids: Option<&[String]>| match s.export_pages(
        ids,
        &pdf,
        &options,
        JobRequest::default(),
        &mut |_| true,
    ) {
        Err(SessionError::Validation(problems)) => problems,
        Err(other) => panic!("{other}"),
        Ok(_) => panic!("exported"),
    };
    let jobs = s.jobs().list().len();
    let problems = refused(&s, Some(&[]));
    assert_eq!(
        (problems[0].path.as_str(), problems[0].code.as_str()),
        ("/page_ids", "range")
    );
    let problems = refused(&s, Some(&[relief.clone(), relief.clone()]));
    assert_eq!(problems[0].path, "/page_ids");
    assert!(problems[0].message.contains("listed twice"), "{problems:?}");
    let missing = carto_core::art::PageId::new().to_string();
    assert!(matches!(
        s.export_pages(Some(std::slice::from_ref(&missing)), &pdf, &options, JobRequest::default(), &mut |_| true),
        Err(SessionError::PageNotFound(id)) if id == missing
    ));
    let empty = Session::new("Empty");
    let problems = refused(&empty, None);
    assert_eq!(problems[0].path, "/page_ids");
    assert_eq!(
        s.jobs().list().len(),
        jobs,
        "a refused export registers no job"
    );

    // The pages in the order asked, with their bleed.
    let bleed = dir.path().join("bleed.pdf");
    let done = pages_export(
        &s,
        Some(&[relief.clone(), poster.clone()]),
        &bleed,
        &PagesExportOptions {
            include_bleed: true,
            ..PagesExportOptions::default()
        },
    );
    let ids: Vec<String> = done.pages.iter().map(|p| p.page_id.to_string()).collect();
    assert_eq!(ids, [relief.clone(), poster.clone()]);
    assert!(done.include_bleed);
    std::fs::remove_file(&bleed).unwrap();
    let jobs = s.jobs().list().len();
    // A spot ink multiplied over the relief page: refused at /format, naming
    // the page, the artwork and the ink, before any job or file (#868).
    let ink = s
        .add_rect(
            &relief,
            RectSpec {
                name: Some("Ink".into()),
                at_pt: [20.0, 700.0],
                size_pt: [50.0, 30.0],
                corner_pt: None,
                fill: Some(
                    ColorValue::spot(
                        "Reflex Blue",
                        100.0,
                        ColorValue::cmyk(100.0, 73.0, 0.0, 2.0),
                    )
                    .into(),
                ),
                stroke: None,
                stroke_width_pt: None,
                index: None,
            },
        )
        .unwrap();
    let ink = ink.node.id.to_string();
    let fill = s.art_appearance_get(&ink).unwrap().slots[0].id.to_string();
    s.art_appearance_set(
        &ink,
        &fill,
        crate::SlotPatch {
            blend: Some(carto_core::display_list::BlendMode::Multiply),
            ..crate::SlotPatch::default()
        },
    )
    .unwrap();
    let problems = refused(&s, None);
    assert_eq!(
        (problems[0].path.as_str(), problems[0].code.as_str()),
        ("/format", "unsupported")
    );
    assert!(
        problems[0]
            .message
            .starts_with("page 2 “Relief”: artwork “Ink” paints the spot ink “Reflex Blue” inside the multiply blend mode"),
        "{problems:?}"
    );
    assert_eq!(
        s.jobs().list().len(),
        jobs,
        "a refused export registers no job"
    );
    assert_eq!(
        std::fs::read_dir(dir.path()).unwrap().count(),
        1,
        "only the square"
    );

    // The poster alone, then the pages in the order asked.
    let only = pages_export(&s, Some(std::slice::from_ref(&poster)), &pdf, &options);
    assert_eq!(only.pages.len(), 1);
    std::fs::write(&pdf, b"existing").unwrap();
    let mut asked = 0;
    let cancelled = s.export_pages(
        Some(std::slice::from_ref(&poster)),
        &pdf,
        &options,
        JobRequest::default(),
        &mut |_| {
            asked += 1;
            false
        },
    );
    assert!(matches!(cancelled, Err(SessionError::Cancelled)));
    assert!(asked > 0);
    assert_eq!(std::fs::read(&pdf).unwrap(), b"existing");
    let names: Vec<_> = std::fs::read_dir(dir.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    assert_eq!(names.len(), 2, "no staged file left: {names:?}");
}

/// `recipe.two-page-a2-a4` (#863) run step by step on the session: the A2
/// poster over the Natural Earth countries and the A4 relief page exported
/// as one PDF whose pages, sizes and optional content groups are the
/// fixture's; the relief page drawn by poppler within the golden DSSIM of
/// its PNG. Skips without the fetched countries.
#[test]
fn the_two_page_fixture_exports_one_pdf_with_its_layers_and_terrain() {
    let test = "the_two_page_fixture_exports_one_pdf_with_its_layers_and_terrain";
    let (fixture, bytes) = carto_testkit::m5::read("recipe.two-page-a2-a4");
    let mut inputs = std::collections::HashMap::new();
    for input in &fixture.inputs {
        let Some(path) = carto_testkit::m5::input(test, input) else {
            return;
        };
        inputs.insert(input.path.rsplit('/').next().unwrap().to_string(), path);
    }
    let recipe: Value = serde_json::from_slice(&bytes).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("d.pdf");
    let input = |name: &str| -> PathBuf {
        let path = recipe["inputs"][name]["path"].as_str().unwrap();
        inputs[path.rsplit('/').next().unwrap()].clone()
    };
    let mut s = Session::new("unset");
    let mut pages: Vec<String> = Vec::new();
    let mut done = None;
    let resolve_page = |pages: &[String], v: &Value| -> String {
        let n: usize = v.as_str().unwrap()["$page:".len()..].parse().unwrap();
        pages[n - 1].clone()
    };
    for step in recipe["steps"].as_array().unwrap() {
        let args = &step["args"];
        match step["op"].as_str().unwrap() {
            "document.project.open_blank" => {
                s = Session::new(args["name"].as_str().unwrap());
                s.project.crs = Crs::parse_auth_string(args["crs"].as_str().unwrap());
            }
            "data.vector.import" => {
                s.import_vector(&input("countries"), args["name"].as_str())
                    .unwrap();
            }
            "terrain.layer.import" => {
                assert_eq!(args["sources"][0]["location"]["path"], "$input:dem");
                assert_eq!(args["processing_crs"], "EPSG:3857");
                import_dem(
                    &mut s,
                    args["name"].as_str().unwrap(),
                    args["map_scale_denominator"].as_f64().unwrap(),
                );
            }
            "page.tree.add" => {
                let size = PageSize::from_name(args["size"].as_str().unwrap()).unwrap();
                let margins: Vec<f64> = serde_json::from_value(args["margins_pt"].clone()).unwrap();
                let id = s
                    .add_page(PageSpec {
                        name: args["name"].as_str().map(str::to_string),
                        size_pt: size.size_pt(false),
                        margins_pt: Some([margins[0], margins[1], margins[2], margins[3]]),
                        bleed_pt: args["bleed_pt"].as_f64(),
                        index: None,
                    })
                    .unwrap()
                    .id
                    .to_string();
                pages.push(id);
            }
            "art.frame.create" => {
                let lonlat: [f64; 2] =
                    serde_json::from_value(args["center_lonlat"].clone()).unwrap();
                let crs = s.project.crs.to_auth_string();
                let centre = carto_data::transform_points(&[lonlat], "EPSG:4326", &crs)[0].unwrap();
                s.add_frame(
                    &resolve_page(&pages, &args["page_id"]),
                    FrameSpec {
                        name: args["name"].as_str().map(str::to_string),
                        at_pt: Some(serde_json::from_value(args["at_pt"].clone()).unwrap()),
                        size_pt: Some(serde_json::from_value(args["size_pt"].clone()).unwrap()),
                        center: Some(centre),
                        scale_denominator: args["scale_denominator"].as_f64(),
                        rotation_deg: None,
                        clip: None,
                        fill: None,
                        stroke: Some(carto_core::style::Color::BLACK.into()),
                        stroke_width_pt: None,
                        index: None,
                    },
                )
                .unwrap();
            }
            "export.pages.run" => {
                let ids: Vec<String> = (args["page_ids"].as_array().unwrap().iter())
                    .map(|v| resolve_page(&pages, v))
                    .collect();
                done = Some(pages_export(
                    &s,
                    Some(&ids),
                    &out,
                    &PagesExportOptions {
                        include_bleed: args["include_bleed"].as_bool().unwrap(),
                        ..PagesExportOptions::default()
                    },
                ));
            }
            other => panic!("the recipe has a step this test does not run: {other}"),
        }
    }
    let done = done.expect("the recipe exports");
    let expected = &fixture.expected;
    for (page, want) in done.pages.iter().zip(expected["pages"].as_array().unwrap()) {
        assert_eq!(page.name, want["name"].as_str().unwrap());
        let size: [f64; 2] = serde_json::from_value(want["size_pt"].clone()).unwrap();
        assert_eq!(page.size_pt, size);
    }
    let layers: Vec<String> = done.pages.iter().flat_map(|p| p.layers.clone()).collect();
    let want: Vec<String> = serde_json::from_value(expected["pdf_layers"].clone()).unwrap();
    assert_eq!(layers, want);
    assert!(
        !done.warnings.iter().any(|w| w.contains("prepared terrain")),
        "{:?}",
        done.warnings
    );
    if !pdf_tools(test) {
        return;
    }
    qpdf_check(&out);
    assert_eq!(
        pdfinfo_sizes(&out, 2),
        [
            "Page 1 size: 1190.55 x 1683.78 pts (A2)",
            "Page 2 size: 595.276 x 841.89 pts (A4)"
        ]
    );
    assert_eq!(qpdf_ocgs(&out), want);
    assert_eq!(expected["tolerance"], "raster_dssim");
    assert_pdf_page_matches_png(&s, &pages[1], &out, 2, [15.0, 15.0, 195.0, 195.0]);
}

/// A terrain layer in a frame with a CRS of its own is not drawn there,
/// with a warning saying why; the layer group stays, so the frame still
/// lists the layer.
#[test]
fn terrain_in_a_frame_with_its_own_crs_is_left_out_with_a_warning() {
    let (_dir, mut s, [_, relief]) = two_pages();
    let frame = s.project.page(relief.parse().unwrap()).unwrap().items[0]
        .id
        .to_string();
    let patch = crate::FramePatch {
        crs: Some(Some("EPSG:32632".into())),
        ..crate::FramePatch::default()
    };
    s.set_frame(&frame, patch).unwrap();
    let job = s
        .prepare_pages_export(Some(&[relief]), &PagesExportOptions::default())
        .unwrap();
    let list = job.display_lists().next().unwrap();
    assert!(images(&list.root).is_empty());
    assert!(
        list.warnings.iter().any(|w| w
            == "map frame “Relief map”: terrain layer “Relief” is not drawn: terrain draws in \
                the map's CRS, and the frame has a CRS of its own"),
        "{:?}",
        list.warnings
    );
}

/// #862 through several pages: the font policy is the whole file's. Under
/// `refuse` the font substitution fixture, as the second page, is refused
/// at `/fonts` naming its page, before any job or file; under
/// `outline_all` both pages export with no font in the file and the
/// project unchanged.
#[test]
fn several_pages_follow_the_font_policy() {
    let (_, bytes) = carto_testkit::m5::read("page.font-substitution-a4");
    let fixture: carto_core::art::Page = serde_json::from_slice(&bytes).unwrap();
    let mut s = Session::new("Fonts");
    page(&mut s, "Cover", PageSize::A4);
    s.project.pages.push(fixture);
    let dir = tempfile::tempdir().unwrap();
    let pdf = dir.path().join("out.pdf");
    let with = |fonts| PagesExportOptions {
        fonts,
        ..PagesExportOptions::default()
    };
    match s.export_pages(
        None,
        &pdf,
        &with(crate::FontPolicy::Refuse),
        JobRequest::default(),
        &mut |_| true,
    ) {
        Err(SessionError::Validation(problems)) => {
            assert_eq!(
                (problems[0].path.as_str(), problems[0].code.as_str()),
                ("/fonts", "font_substituted")
            );
            assert!(
                problems[0].message.starts_with("page 2 “")
                    && problems[0]
                        .message
                        .contains("“Aventa Next” is not installed"),
                "{problems:?}"
            );
        }
        Err(other) => panic!("{other}"),
        Ok(_) => panic!("exported"),
    }
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    assert!(s.jobs().list().is_empty());

    let before = crate::revision::content_json(&s.project_json().unwrap());
    let done = pages_export(&s, None, &pdf, &with(crate::FontPolicy::OutlineAll));
    assert_eq!(done.pages.len(), 2);
    let bytes = std::fs::read(&pdf).unwrap();
    let text = String::from_utf8_lossy(&bytes);
    assert!(!text.contains("/FontFile") && !text.contains("/Type0"));
    assert_eq!(
        crate::revision::content_json(&s.project_json().unwrap()),
        before
    );
}

/// A spot ink painted with one alternate on one page and another on the
/// next is a warning of the export, naming both (#868).
#[test]
fn a_spot_ink_with_two_alternates_across_pages_is_a_warning() {
    let mut s = Session::new("Inks");
    for (name, alternate) in [
        ("Front", ColorValue::cmyk(100.0, 73.0, 0.0, 2.0)),
        ("Back", ColorValue::cmyk(100.0, 80.0, 0.0, 0.0)),
    ] {
        let id = page(&mut s, name, PageSize::A4);
        s.add_rect(
            &id,
            RectSpec {
                name: Some(format!("{name} ink")),
                at_pt: [20.0, 20.0],
                size_pt: [50.0, 30.0],
                corner_pt: None,
                fill: Some(ColorValue::spot("Reflex Blue", 100.0, alternate).into()),
                stroke: None,
                stroke_width_pt: None,
                index: None,
            },
        )
        .unwrap();
    }
    s.prepare_pages_export(None, &PagesExportOptions::default())
        .unwrap();
    let warnings = s.last_render_warnings();
    assert!(
        warnings.iter().any(|w| w
            == "the spot ink “Reflex Blue” has two alternates: artwork “Front ink” shows it \
                as cmyk(100,73,0,2), artwork “Back ink” as cmyk(100,80,0,0); both print on \
                the one “Reflex Blue” plate, so check which is meant"),
        "{warnings:?}"
    );
}

/// An 8 × 8 checker of two warm colours as PNG bytes: a pattern tile.
fn checker_png() -> Vec<u8> {
    let mut rgba = Vec::with_capacity(8 * 8 * 4);
    for y in 0..8 {
        for x in 0..8 {
            rgba.extend_from_slice(if (x / 4 + y / 4) % 2 == 0 {
                &[232, 218, 179, 255]
            } else {
                &[121, 85, 72, 255]
            });
        }
    }
    let mut png = carto_render::PngWriter::new(Vec::new(), 8, 8, true, 72.0).unwrap();
    png.write_strip(&carto_render::Strip {
        y: 0,
        width: 8,
        height: 8,
        depth: carto_render::SampleDepth::Eight,
        rgba,
    })
    .unwrap();
    png.finish().unwrap()
}

/// #875 on the session: an A4 page whose map frame draws a layer filled
/// with a gradient (one stop translucent), a layer filled with an image
/// pattern at the layer's opacity and a layer multiplied over them
/// exports to PDF through export.page.run and export.pages.run, where it
/// was refused before, as shadings, a tiling pattern and a blend mode; and
/// poppler draws it within the golden DSSIM of the page's PNG export.
#[test]
fn a_frame_with_gradient_pattern_and_multiplied_layers_exports_to_pdf() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = Session::new("Fills");
    s.project.crs = Crs::Epsg { code: 3857 };
    let mut import = |name: &str, [x0, y0, x1, y1]: [f64; 4]| {
        let path = dir.path().join(format!("{name}.geojson"));
        std::fs::write(
            &path,
            format!(
                r#"{{"type":"FeatureCollection","features":[{{"type":"Feature","properties":{{}},
                "geometry":{{"type":"Polygon","coordinates":[[[{x0},{y0}],[{x1},{y0}],[{x1},{y1}],
                [{x0},{y1}],[{x0},{y0}]]]}}}}]}}"#
            ),
        )
        .unwrap();
        s.import_vector(&path, Some(name)).unwrap().id
    };
    let graded = import("Graded", [9.93, 49.97, 10.05, 50.05]);
    let patterned = import("Patterned", [9.99, 50.0, 10.1, 50.08]);
    let multiplied = import("Multiplied", [9.96, 49.95, 10.06, 50.03]);
    s.add_asset("checker.png", checker_png()).unwrap();
    s.set_style_json(
        &graded,
        r##"{"rules": [{"name": "graded", "symbol": {"layers": [
          {"type": "fill", "color": "#90caf9", "gradient": {"kind": {"type": "linear", "angle_deg": 90},
           "stops": [{"offset": 0, "color": "#bbdefb"}, {"offset": 1, "color": "#1e88e580"}]}}]}}]}"##,
    )
    .unwrap();
    s.set_style_json(
        &patterned,
        r##"{"rules": [{"name": "patterned", "symbol": {"layers": [
          {"type": "pattern", "asset": "checker.png", "scale": 3.84, "opacity": 0.8}]}}]}"##,
    )
    .unwrap();
    s.set_style_json(
        &multiplied,
        r##"{"rules": [{"name": "multiplied", "symbol": {"layers": [
          {"type": "fill", "color": "#ef9a9a"}]}}]}"##,
    )
    .unwrap();
    s.set_layer_blend(&multiplied, "multiply").unwrap();
    let a4 = page(&mut s, "Fills", PageSize::A4);
    frame(&mut s, &a4, "Map", [5.08, 5.08], [150.0, 150.0], 200_000.0);

    let pdf = dir.path().join("fills.pdf");
    let options = PageExportOptions {
        format: PageExportFormat::Pdf,
        ..PageExportOptions::default()
    };
    let Started::New(done) = s
        .export_page(&a4, &pdf, &options, JobRequest::default(), &mut |_| true)
        .unwrap()
    else {
        panic!("existing job");
    };
    assert_eq!(done.format, PageExportFormat::Pdf);
    let job = s.job_record(&done.job_id).unwrap();
    assert_eq!(job.state, JobState::Completed);
    assert_eq!(job.operation_id.as_deref(), Some("export.page.run"));
    let bytes = std::fs::read(&pdf).unwrap();
    let text = String::from_utf8_lossy(&bytes);
    assert!(text.contains("/ShadingType 2"), "the gradient");
    assert!(text.contains("/S /Luminosity"), "its translucent stop");
    assert!(text.contains("/PatternType 1"), "the pattern");
    assert!(text.contains("/Interpolate false"), "sampled nearest");
    assert!(text.contains("/BM /Multiply"), "the multiplied layer");

    let all = dir.path().join("all.pdf");
    let done = pages_export(&s, None, &all, &PagesExportOptions::default());
    assert_eq!(done.pages.len(), 1);
    assert_eq!(
        done.pages[0].layers,
        ["Map / Graded", "Map / Patterned", "Map / Multiplied"]
    );
    assert!(String::from_utf8_lossy(&std::fs::read(&all).unwrap()).contains("/ShadingType 2"));

    let test = "a_frame_with_gradient_pattern_and_multiplied_layers_exports_to_pdf";
    if !pdf_tools(test) {
        return;
    }
    qpdf_check(&pdf);
    qpdf_check(&all);
    // Against the PNG export at 150 dpi, the whole page through Splash and
    // Cairo at 150 dpi, cropped to the export's 1240 pixels (poppler
    // rounds A4's 1240.16 up). Not scaled to fit as
    // `assert_pdf_page_matches_png` does: Splash would move the pattern's
    // nearest-sampled cell edges by a pixel there. The frame's corner is
    // on a whole pixel (5.08 mm is 30 pixels) and a pattern pixel is 8, so
    // no cell edge falls on half a pixel, where rounding decides.
    let png = dir.path().join("fills.png");
    let options = PageExportOptions {
        format: PageExportFormat::Png,
        dpi: 150.0,
        ..PageExportOptions::default()
    };
    let Started::New(done) = s
        .export_page(&a4, &png, &options, JobRequest::default(), &mut |_| true)
        .unwrap()
    else {
        panic!("existing job");
    };
    let (w, h) = (done.width_px.unwrap(), done.height_px.unwrap());
    let reference = carto_testkit::golden::read_png(&png).unwrap();
    let bound = Tolerance::RasterDssim.bound();
    for tool in ["pdftoppm", "pdftocairo"] {
        let out = dir.path().join(tool);
        let status = std::process::Command::new(tool)
            .args(["-png", "-singlefile", "-r", "150"])
            .arg(&pdf)
            .arg(&out)
            .status()
            .unwrap();
        assert!(status.success());
        let drawn = carto_testkit::golden::read_png(&out.with_extension("png")).unwrap();
        let drawn = crop(&drawn, [0, 0, w, h]);
        let score = carto_testkit::golden::dssim(&reference.rgba, &drawn, w, h);
        eprintln!("{tool} vs PNG at 150 dpi, DSSIM {score:e} (bound {bound})");
        assert!(score <= bound, "{tool}: DSSIM {score} > {bound}");
    }
}
