use super::*;
use carto_core::display_list::{Halo, ImageItem, Path, PathItem, TextItem};
use std::io::Cursor;

type Error = Box<dyn std::error::Error>;

fn plain(
    out: &mut impl Write,
    spec: ProofPng,
    list: &mut DisplayList,
    control: &TerrainReadControl,
    progress: impl FnMut(u32),
) -> Result<(), Error> {
    write(
        out,
        list,
        spec,
        control,
        |list, _, draw| draw(list),
        progress,
    )
}

fn decode(bytes: &[u8], spec: ProofPng) -> Vec<u8> {
    let mut reader = png::Decoder::new(Cursor::new(bytes)).read_info().unwrap();
    let info = reader.info();
    assert_eq!((info.width, info.height), (spec.width, spec.height));
    assert_eq!(info.bit_depth, png::BitDepth::Eight);
    assert_eq!(info.srgb, Some(png::SrgbRenderingIntent::Perceptual));
    let density = info.pixel_dims.unwrap();
    assert_eq!(density.unit, png::Unit::Meter);
    let expected = match spec.dpi {
        300 => 11811,
        72 => 2835,
        _ => unreachable!(),
    };
    assert_eq!((density.xppu, density.yppu), (expected, expected));
    let mut bytes = vec![0; reader.output_buffer_size().unwrap()];
    let frame = reader.next_frame(&mut bytes).unwrap();
    reader.finish().unwrap();
    if has_alpha(spec.background) {
        assert_eq!(frame.color_type, png::ColorType::Rgba);
        bytes
    } else {
        assert_eq!(frame.color_type, png::ColorType::Rgb);
        bytes
            .chunks_exact(3)
            .flat_map(|p| [p[0], p[1], p[2], 255])
            .collect()
    }
}

#[test]
fn hydrated_windows_write_disjoint_pixels_in_order_over_odd_edges() {
    let control = TerrainReadControl::new(32 << 20).unwrap();
    let spec = ProofPng {
        width: 2071,
        height: 517,
        dpi: 72,
        background: None,
    };
    let mut out = Vec::new();
    let mut rows = Vec::new();
    let mut calls = 0;
    let pixel = |x: u32, y: u32| [x as u8, y as u8, (x ^ y) as u8, 255];
    write::<_, Error>(
        &mut out,
        &mut DisplayList::default(),
        spec,
        &control,
        |list, [x, y, w, h], draw| {
            calls += 1;
            assert!(w <= TILE_WIDTH + 2 * GUARD && h <= STRIP_HEIGHT + 2 * GUARD);
            assert!(x + w <= spec.width && y + h <= spec.height);
            if calls == 5 {
                assert_eq!((x, y), (TILE_WIDTH - GUARD, STRIP_HEIGHT - GUARD));
            }
            let rgba: Vec<_> = (y..y + h)
                .flat_map(|j| (x..x + w).flat_map(move |i| pixel(i, j)))
                .collect();
            list.root.items = vec![Item::Image(ImageItem {
                width: w,
                height: h,
                rgba: rgba.into(),
                dest: [x as f32, y as f32, w as f32, h as f32],
            })];
            let tile = draw(list);
            list.root.items.clear();
            tile
        },
        |n| rows.push(n),
    )
    .unwrap();
    assert_eq!(calls, 9);
    assert_eq!(rows, [256, 512, 517]);
    let pixels = decode(&out, spec);
    for (i, actual) in pixels.chunks_exact(4).enumerate() {
        let i = i as u32;
        assert_eq!(actual, pixel(i % spec.width, i / spec.width));
    }
    assert_eq!(control.used_bytes(), 0);
}

#[test]
fn tagged_proof_matches_clipped_type_halo_and_shadow_across_both_seams() {
    use carto_testkit::golden::{THRESHOLD, dssim};
    let control = TerrainReadControl::new(96 << 20).unwrap();
    let mut list = DisplayList::default();
    let mut region = Group {
        clip: Some(Path::circle(238., 64., 41.)),
        opacity: 0.72,
        effects: vec![Effect::DropShadow {
            offset: [4., 6.],
            sigma: 2.,
            color: Color::BLACK,
        }],
        ..Default::default()
    };
    region.push(Item::Path(PathItem {
        path: Path::polygon(&[[179., 38.], [267., 38.], [267., 76.], [179., 76.]]),
        fill: Some(Color::rgb(51, 120, 150).into()),
        stroke: None,
        feature: None,
    }));
    list.root.push(Item::Group(region));
    list.root.push(Item::Text(TextItem {
        halo: Some(Halo {
            color: Color::WHITE,
            width: 0.9,
        }),
        ..TextItem::new("Lakeshore", [221., 65.], 11., Color::BLACK)
    }));
    for background in [None, Some(Color::rgb(252, 245, 230))] {
        let spec = ProofPng {
            width: 1199,
            height: 535,
            dpi: 300,
            background,
        };
        let mut bytes = Vec::new();
        plain(&mut bytes, spec, &mut list, &control, |_| {}).unwrap();
        let mut retry = Vec::new();
        plain(&mut retry, spec, &mut list, &control, |_| {}).unwrap();
        assert_eq!(bytes, retry);
        let actual = decode(&bytes, spec);
        let reference = render_export_tile(
            &list,
            [0, 0, spec.width, spec.height],
            [300. / 72.; 2],
            background,
            SampleDepth::Eight,
            &control,
        )
        .unwrap();
        assert_eq!(&actual[..4], &reference.rgba[..4]);
        assert_eq!(actual[3], if background.is_none() { 0 } else { 255 });
        // As in the ordinary raster writer, Skia re-quantizes paths that
        // cross a device clip. Check both the full crop and the intersection.
        assert!(dssim(&reference.rgba, &actual, spec.width, spec.height) < THRESHOLD / 4.);
        let seam = |rgba: &[u8]| -> Vec<u8> {
            (192..320)
                .flat_map(|y| {
                    let start = (y * spec.width as usize + 960) * 4;
                    rgba[start..start + 128 * 4].iter().copied()
                })
                .collect()
        };
        assert!(dssim(&seam(&reference.rgba), &seam(&actual), 128, 128) < THRESHOLD);
    }
    assert_eq!(control.used_bytes(), 0);
}

struct Failing<'a> {
    control: &'a TerrainReadControl,
    chunk: &'static [u8],
    injected: bool,
}

impl Write for Failing<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        assert!(self.control.used_bytes() > 0);
        if !self.injected && !bytes.is_empty() && bytes == self.chunk {
            self.injected = true;
            return Ok(bytes.len() - 1);
        }
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        assert!(self.control.used_bytes() > 0);
        if self.chunk.is_empty() {
            self.injected = true;
            Err(io::Error::other("injected flush failure"))
        } else {
            Ok(())
        }
    }
}

#[test]
fn short_writes_during_final_idat_iend_or_flush_refuse_and_release() {
    let control = TerrainReadControl::new(16 << 20).unwrap();
    let spec = ProofPng {
        width: 17,
        height: 9,
        dpi: 300,
        background: None,
    };
    let mut list = DisplayList::default();
    for chunk in [b"IDAT".as_slice(), b"IEND", b""] {
        let mut out = Failing {
            control: &control,
            chunk,
            injected: false,
        };
        let result = plain(&mut out, spec, &mut list, &control, |_| {});
        assert!(out.injected);
        assert!(result.is_err());
        assert_eq!(control.used_bytes(), 0);
    }
    let mut retry = Vec::new();
    plain(&mut retry, spec, &mut list, &control, |_| {}).unwrap();
    assert!(decode(&retry, spec).iter().all(|v| *v == 0));
}

#[test]
fn stop_between_strips_and_refusal_before_header_release_the_budget() {
    let control = TerrainReadControl::new(32 << 20).unwrap();
    let mut out = Vec::new();
    let mut list = DisplayList::default();
    let spec = ProofPng {
        width: 7200,
        height: 10800,
        dpi: 300,
        background: None,
    };
    let layout = spec.layout(&list.root).unwrap();
    let budget = TerrainReadControl::new(layout.bytes - 1).unwrap();
    assert!(plain(&mut out, spec, &mut list, &budget, |_| {}).is_err());
    assert!(out.is_empty());
    assert_eq!(budget.used_bytes(), 0);
    let shorter = ProofPng {
        height: 512,
        ..spec
    };
    let err = plain(&mut out, shorter, &mut list, &control, |n| {
        assert_eq!(n, 256);
        control.cancel();
    })
    .unwrap_err();
    assert!(matches!(
        err.downcast_ref::<TerrainReadError>(),
        Some(TerrainReadError::Cancelled)
    ));
    assert_eq!(control.used_bytes(), 0);
    assert_eq!(control.peak_bytes(), layout.bytes);
    assert!(layout.bytes < 16 << 20);
}
