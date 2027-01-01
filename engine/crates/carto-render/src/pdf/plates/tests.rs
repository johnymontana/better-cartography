use super::*;
use crate::pdf::{FontPolicy, PdfFrame, write_pdf_document};
use carto_core::{
    art::ArtId,
    display_list::{Effect, Halo, ImageItem, Path, PathItem, Stroke, TextItem},
    style::Color,
};
use std::{io, process::Command};

const SIZE: [u32; 2] = [130, 193];

fn rows(first: u32, count: u32) -> Vec<u8> {
    (first..first + count)
        .flat_map(|y| {
            (0..SIZE[0]).flat_map(move |x| {
                [
                    (x * 5 + y * 13) as u8,
                    (y * 3) as u8,
                    157,
                    if x < 8 || y == 100 { 82 } else { 255 },
                ]
            })
        })
        .collect()
}

fn route(w: f32, color: Color) -> Item {
    Item::Path(PathItem {
        path: Path::polyline(&[[2., 3.], [13., 36.], [44., 79.]]),
        fill: None,
        stroke: Some(Stroke::new(color, w)),
        feature: None,
    })
}

fn fixture() -> (DisplayList, u64) {
    let rgba: ImagePixels = vec![0; 4].into();
    let id = rgba.cache_identity();
    let slot = Item::Image(ImageItem {
        width: 1,
        height: 1,
        rgba,
        dest: [0., 0., 49.125, 88.625],
    });
    let mut t = TextItem::new("Lake", [0., 0.], 9., Color::BLACK);
    t.halo = Some(Halo {
        width: 1.3,
        color: Color::WHITE,
    });
    let clip = Group {
        clip: Some(Path::polygon(&[
            [0., 0.],
            [49.125, 0.],
            [49.125, 88.625],
            [0., 88.625],
        ])),
        items: vec![
            slot,
            route(3., Color::WHITE),
            route(1.5, Color::BLACK),
            Item::Group(Group {
                transform: [0.8, -0.6, 0.6, 0.8, 13., 22.],
                items: vec![Item::Text(t)],
                ..Group::default()
            }),
        ],
        ..Group::default()
    };
    let frame = Group {
        id: Some("terrain-frame-private".into()),
        name: Some("South".into()),
        transform: [0.8, 0.6, -0.6, 0.8, 61.25, 5.75],
        opacity: 0.875,
        items: vec![Item::Group(clip)],
        ..Group::default()
    };
    let mut layer = Group::named("Rivers");
    layer.id = Some("rivers".into());
    layer.push(route(0.75, Color::BLACK));
    let mut map = Group::named("map");
    map.push(Item::Group(layer));
    let mut plan = Group::named("Inset");
    plan.push(Item::Group(map));
    let mut page = DisplayList::default();
    page.root.transform[4] = 3.25;
    page.root.transform[5] = 3.25;
    page.root.push(Item::Group(frame));
    page.root.push(Item::Group(plan));
    (page, id)
}

fn clip(page: &mut DisplayList) -> &mut Group {
    let Item::Group(g) = &mut page.root.items[0] else {
        unreachable!()
    };
    let Item::Group(c) = &mut g.items[0] else {
        unreachable!()
    };
    c
}

fn page() -> (PdfPage, PdfPageLayers) {
    (
        PdfPage::with_bleed([136.5, 123.25], 3.25),
        PdfPageLayers {
            frames: vec![PdfFrame {
                id: ArtId::new(),
                name: "Inset".into(),
            }],
        },
    )
}

fn options(fonts: FontPolicy) -> PdfOptions {
    PdfOptions {
        compress: false,
        fonts,
        ..Default::default()
    }
}

fn write(
    dl: &DisplayList,
    opts: &PdfOptions,
    file: &mut dyn Write,
    source: PdfPlateSource<'_>,
) -> Result<u64, PdfError> {
    let (page, layers) = page();
    write_pdf_plates(
        &[(dl, page, layers)],
        opts,
        &IccProfiles::default(),
        file,
        source,
    )
}

fn encode(dl: &DisplayList, key: u64, opts: &PdfOptions) -> Vec<u8> {
    let mut file = Vec::new();
    let mut row = 0;
    let control = TerrainReadControl::new(64 << 20).unwrap();
    let bytes = write(
        dl,
        opts,
        &mut file,
        PdfPlateSource {
            films: &BTreeMap::from([(key, SIZE)]),
            read: &mut |id, y, n| {
                assert_eq!((id, y), (key, row));
                assert!((1..=64).contains(&n));
                row += n;
                Ok(rows(y, n).into())
            },
            control: control.clone(),
            max_bytes: 8 << 20,
        },
    )
    .unwrap();
    assert_eq!(bytes, file.len() as u64);
    assert_eq!(row, SIZE[1]);
    assert_eq!(control.used_bytes(), 0);
    file
}

#[test]
fn one_image_and_soft_mask_keep_the_original_clip_bleed_text_and_plan_layers() {
    let (dl, key) = fixture();
    let opts = options(FontPolicy::Embed);
    let bytes = encode(&dl, key, &opts);
    assert_eq!(bytes, encode(&dl, key, &opts));
    let pdf = String::from_utf8_lossy(&bytes);
    assert_eq!(pdf.matches("/Subtype /Image").count(), 2);
    for token in [
        "/Width 130",
        "/Height 193",
        "/DeviceGray",
        "/SMask ",
        "/ToUnicode",
        "/MediaBox [0 0 143 129.75]",
        "/BleedBox [0 0 143 129.75]",
        "/TrimBox [3.25 3.25 139.75 126.5]",
        "1 0 0 -1 0 129.75 cm",
        "1 0 0 1 3.25 3.25 cm",
        "0.8 0.6 -0.6 0.8 61.25 5.75 cm",
        "49.125 0 0 -88.625 0 88.625 cm",
        "W\nn\n",
        "/S /Transparency",
        "1.5 w",
        "3 w",
        "/Name (Inset / Rivers)",
        "/OC /oc1 BDC",
    ] {
        assert!(pdf.contains(token), "missing {token}");
    }
    for token in [
        "/GPTS",
        "/LPTS",
        "/Measure ",
        "/VP [",
        "terrain-frame-private",
        "/OutputIntents",
    ] {
        assert!(!pdf.contains(token), "unexpected {token}");
    }
    let outline = encode(&dl, key, &options(FontPolicy::OutlineAll));
    assert!(!String::from_utf8_lossy(&outline).contains("/ToUnicode"));
}

#[test]
fn rotated_plate_matches_a_single_dense_image_in_optional_independent_readers() {
    let (mut dl, key) = fixture();
    let opts = options(FontPolicy::Embed);
    let bytes = encode(&dl, key, &opts);
    let Item::Image(image) = &mut clip(&mut dl).items[0] else {
        unreachable!()
    };
    [image.width, image.height] = SIZE;
    image.rgba = rows(0, SIZE[1]).into();
    let (page, layers) = page();
    let reference = write_pdf_document(&[(&dl, page, layers)], &opts).unwrap();
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("terrain.pdf"), bytes).unwrap();
    std::fs::write(dir.path().join("dense.pdf"), reference).unwrap();
    if let Ok(out) = Command::new("pdftotext")
        .current_dir(dir.path())
        .args(["terrain.pdf", "-"])
        .output()
    {
        assert!(out.status.success());
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(
            text.split_whitespace().collect::<String>().contains("Lake"),
            "{text}"
        );
    } else {
        eprintln!("skipped PDF text extraction: pdftotext unavailable");
    }
    for reader in ["pdftoppm", "mutool"] {
        if Command::new(reader).arg("-v").output().is_err() {
            eprintln!("skipped rotated PDF comparison with {reader}: tool unavailable");
            continue;
        }
        for dpi in ["96", "384"] {
            let raster = |name: &str| {
                let mut cmd = Command::new(reader);
                let file = format!("{name}.pdf");
                let out = format!("{name}.png");
                cmd.current_dir(dir.path());
                if reader == "mutool" {
                    cmd.args(["draw", "-q", "-r", dpi, "-o", &out, &file, "1"]);
                } else {
                    cmd.args(["-r", dpi, "-png", "-singlefile", &file, name]);
                }
                assert!(cmd.status().unwrap().success());
                carto_testkit::golden::read_png(&dir.path().join(out))
                    .unwrap()
                    .rgba
            };
            let actual = raster("terrain");
            assert!(actual.chunks_exact(4).any(|p| p[0].abs_diff(p[2]) > 40));
            assert!(
                actual == raster("dense"),
                "strip edge or placement mismatch in {reader} at {dpi} dpi"
            );
        }
    }
}

#[test]
fn unsupported_effects_missing_fonts_stale_slots_and_low_memory_refuse_before_reads() {
    let (dl, key) = fixture();
    let refused = |dl: &DisplayList, size: [u32; 2], memory| {
        let control = TerrainReadControl::new(memory).unwrap();
        let mut file = Vec::new();
        let result = write(
            dl,
            &options(FontPolicy::Refuse),
            &mut file,
            PdfPlateSource {
                films: &BTreeMap::from([(key, size)]),
                read: &mut |_, _, _| panic!("unapproved plate read"),
                control: control.clone(),
                max_bytes: 1 << 20,
            },
        );
        assert!(file.is_empty());
        assert_eq!(control.used_bytes(), 0);
        result.unwrap_err()
    };
    let mut missing = dl.clone();
    let Item::Group(word) = &mut clip(&mut missing).items[3] else {
        unreachable!()
    };
    let Item::Text(t) = &mut word.items[0] else {
        unreachable!()
    };
    t.font.family = Some("Aventa Next".into());
    assert!(matches!(
        refused(&missing, SIZE, 64 << 20),
        PdfError::FontPolicy(_)
    ));
    let mut filtered = dl.clone();
    filtered.root.effects.push(Effect::Blur { sigma: 1. });
    assert!(
        refused(&filtered, SIZE, 64 << 20)
            .to_string()
            .contains("South")
    );
    filtered.root.effects[0] = Effect::Blur { sigma: f32::NAN };
    assert!(
        refused(&filtered, SIZE, 64 << 20)
            .to_string()
            .contains("invalid effect")
    );
    let mut stale = dl.clone();
    let Item::Image(i) = &mut clip(&mut stale).items[0] else {
        unreachable!()
    };
    i.rgba = vec![0; 4].into();
    assert!(
        refused(&stale, SIZE, 64 << 20)
            .to_string()
            .contains("South")
    );
    assert!(matches!(refused(&dl, SIZE, 4096), PdfError::Plate(_)));
    assert!(matches!(
        refused(&dl, [32768, 32768], 64 << 20),
        PdfError::Plate(_)
    ));
}

#[test]
fn cancellation_in_a_strip_and_late_output_failures_are_not_successes() {
    struct Sink {
        written: usize,
    }
    impl Write for Sink {
        fn write(&mut self, b: &[u8]) -> io::Result<usize> {
            self.written += b.len();
            Ok(b.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Err(io::Error::other("final write failed"))
        }
    }
    let (dl, key) = fixture();
    let opts = options(FontPolicy::Embed);
    let bytes = encode(&dl, key, &opts).len() as u64;
    for case in ["stop", "short", "payload", "flush"] {
        let mut sink = Sink { written: 0 };
        let control = TerrainReadControl::new(64 << 20).unwrap();
        let err = write(
            &dl,
            &opts,
            &mut sink,
            PdfPlateSource {
                films: &BTreeMap::from([(key, SIZE)]),
                read: &mut |_, y, n| {
                    if y == 64 {
                        match case {
                            "stop" => control.cancel(),
                            "short" => return Ok(vec![0; 5].into()),
                            _ => {}
                        }
                    }
                    Ok(rows(y, n).into())
                },
                control: control.clone(),
                max_bytes: if case == "payload" { bytes - 1 } else { bytes },
            },
        )
        .unwrap_err();
        assert_eq!(control.used_bytes(), 0);
        if case == "flush" {
            assert_eq!(sink.written, bytes as usize);
        } else {
            assert_eq!(sink.written, 0);
        }
        match case {
            "stop" => assert!(matches!(err, PdfError::Cancelled)),
            "short" => assert!(err.to_string().contains("Incomplete scanlines")),
            "payload" => assert!(err.to_string().contains("PDF allowance")),
            _ => assert!(err.to_string().contains("final write failed")),
        }
    }
}

#[test]
fn precharge_fits_a_24_by_36_inch_sheet_at_300_ppi_without_reading_its_pixels() {
    let (dl, key) = fixture();
    let (sheet, layers) = page();
    let control = TerrainReadControl::new(1 << 30).unwrap();
    let films = BTreeMap::from([(key, [7200, 10800])]);
    let mut read = |_: u64, _: u32, _: u32| -> Result<ImagePixels, RenderError> {
        panic!("reading during admission")
    };
    let admitted = inspect::prepare(
        &[(&dl, sheet, layers)],
        &options(FontPolicy::Embed),
        &IccProfiles::default(),
        PdfPlateSource {
            films: &films,
            read: &mut read,
            control: control.clone(),
            max_bytes: PDF_LIMIT,
        },
    )
    .unwrap();
    // Includes the PDF container and one in-flight compressed plate.
    assert!(control.used_bytes() > 2 * 7200 * 10800 * 4);
    assert!(control.used_bytes() < 768 << 20);
    drop(admitted);
    assert_eq!(control.used_bytes(), 0);
}
