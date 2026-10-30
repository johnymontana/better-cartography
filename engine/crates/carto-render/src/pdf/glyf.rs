//! A TrueType font built from glyph outlines (#857), for a face the
//! subsetter cannot read or instance: Apple's `hvgl` faces (PingFang, the
//! system's CJK fallback), CFF2 faces and variable faces at the instance
//! Skia shaped them in. The outlines are Skia's own, at [`UNITS_PER_EM`],
//! so the glyphs are the ones the raster backend draws: quadratics as
//! they are, conics as Skia splits them into quadratics, cubics split
//! until a quadratic is within [`CUBIC_TOLERANCE`] font units of them.
//!
//! The font has what a PDF's CIDFontType2 needs and nothing more (`head`,
//! `hhea`, `maxp`, `hmtx`, `loca`, `glyf`, `name`, `post`; the PDF's
//! CIDToGIDMap and ToUnicode replace `cmap`), glyph `i` being CID `i`. Its
//! bytes depend only on its input: no dates, no checksums of anything else.

use skia_safe::{Path as SkPath, PathVerb, Point};

/// The em of a built font: an outline point is within half a unit of
/// Skia's, 0.006 pt at 48 pt.
pub(super) const UNITS_PER_EM: u16 = 2048;

/// How far, in font units, a quadratic may be from the cubic it replaces.
const CUBIC_TOLERANCE: f32 = 0.25;

/// One glyph of a built font.
#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct Glyph {
    /// Closed contours of `(x, y, on_curve)` in font units, y up.
    pub contours: Vec<Vec<(i16, i16, bool)>>,
    /// Advance width in font units.
    pub advance: u16,
}

/// What a built font says about itself, in font units ([`UNITS_PER_EM`]).
pub(super) struct Header<'a> {
    pub postscript_name: &'a str,
    pub family: &'a str,
    pub ascender: i16,
    pub descender: i16,
    /// Degrees, counter-clockwise from vertical (negative leans right).
    pub italic_angle: f32,
    pub fixed_pitch: bool,
}

/// `path` (Skia's outline at [`UNITS_PER_EM`], y down) as TrueType
/// contours, y up, rounded to whole font units.
pub(super) fn contours(path: &SkPath) -> Vec<Vec<(i16, i16, bool)>> {
    let unit = |p: Point| -> (i16, i16) {
        let r = |v: f32| v.round().clamp(f32::from(i16::MIN), f32::from(i16::MAX)) as i16;
        (r(p.x), r(-p.y))
    };
    let mut out = Vec::new();
    let mut contour: Vec<(i16, i16, bool)> = Vec::new();
    let mut finish = |contour: &mut Vec<(i16, i16, bool)>| {
        // The contour is closed implicitly: an on-curve end on its start
        // repeats it.
        if contour.len() > 1 && contour.first() == contour.last() {
            contour.pop();
        }
        if contour.len() >= 2 {
            out.push(std::mem::take(contour));
        } else {
            contour.clear();
        }
    };
    for rec in path.iter() {
        let points = rec.points();
        match rec.verb() {
            PathVerb::Move => {
                finish(&mut contour);
                if let Some(p) = points.last() {
                    let (x, y) = unit(*p);
                    contour.push((x, y, true));
                }
            }
            PathVerb::Line if points.len() == 2 => {
                let (x, y) = unit(points[1]);
                contour.push((x, y, true));
            }
            PathVerb::Quad if points.len() == 3 => {
                quad(&mut contour, unit(points[1]), unit(points[2]));
            }
            PathVerb::Conic if points.len() == 3 => {
                const POW2: usize = 2;
                let mut quads = [Point::default(); 1 + 2 * (1 << POW2)];
                let n = SkPath::convert_conic_to_quads(
                    points[0],
                    points[1],
                    points[2],
                    rec.conic_weight(),
                    &mut quads,
                    POW2,
                )
                .unwrap_or(0);
                if n == 0 {
                    let (x, y) = unit(points[2]);
                    contour.push((x, y, true));
                }
                for q in quads[1..].chunks_exact(2).take(n) {
                    quad(&mut contour, unit(q[0]), unit(q[1]));
                }
            }
            PathVerb::Cubic if points.len() == 4 => {
                for [c, p] in cubic_to_quads([points[0], points[1], points[2], points[3]]) {
                    quad(&mut contour, unit(c), unit(p));
                }
            }
            PathVerb::Close => finish(&mut contour),
            _ => {
                if let Some(p) = points.last() {
                    let (x, y) = unit(*p);
                    contour.push((x, y, true));
                }
            }
        }
    }
    finish(&mut contour);
    out
}

fn quad(contour: &mut Vec<(i16, i16, bool)>, c: (i16, i16), p: (i16, i16)) {
    contour.push((c.0, c.1, false));
    contour.push((p.0, p.1, true));
}

/// A cubic as quadratics `[control, end]`: split into `n` equal pieces,
/// each replaced by the quadratic through its ends whose control is
/// `(3 (c1 + c2) − (p0 + p3)) / 4`, which is within
/// `√3 / 36 · |p3 − 3 c2 + 3 c1 − p0|` of it; `n` makes that at most
/// [`CUBIC_TOLERANCE`].
fn cubic_to_quads(c: [Point; 4]) -> Vec<[Point; 2]> {
    let third = c[3] - c[2] * 3.0 + c[1] * 3.0 - c[0];
    let error = 3f32.sqrt() / 36.0 * third.length();
    let n = ((error / CUBIC_TOLERANCE).cbrt().ceil() as usize).clamp(1, 64);
    let at = |t: f32| {
        let u = 1.0 - t;
        c[0] * (u * u * u)
            + c[1] * (3.0 * u * u * t)
            + c[2] * (3.0 * u * t * t)
            + c[3] * (t * t * t)
    };
    let derivative = |t: f32| {
        let u = 1.0 - t;
        (c[1] - c[0]) * (3.0 * u * u)
            + (c[2] - c[1]) * (6.0 * u * t)
            + (c[3] - c[2]) * (3.0 * t * t)
    };
    (0..n)
        .map(|i| {
            let (t0, t1) = (i as f32 / n as f32, (i + 1) as f32 / n as f32);
            let dt = t1 - t0;
            // The piece's own control points.
            let p0 = at(t0);
            let p3 = at(t1);
            let c1 = p0 + derivative(t0) * (dt / 3.0);
            let c2 = p3 - derivative(t1) * (dt / 3.0);
            let control = ((c1 + c2) * 3.0 - (p0 + p3)) * 0.25;
            [control, p3]
        })
        .collect()
}

/// The font's bytes (see the module documentation): `glyphs[i]` is glyph
/// and CID `i`, glyph 0 the `.notdef`.
pub(super) fn truetype(glyphs: &[Glyph], header: &Header) -> Vec<u8> {
    let count = u16::try_from(glyphs.len()).unwrap_or(u16::MAX);
    let glyphs = &glyphs[..usize::from(count)];
    let mut glyf = Vec::new();
    let mut loca: Vec<u32> = Vec::with_capacity(glyphs.len() + 1);
    let mut hmtx = Vec::with_capacity(glyphs.len() * 4);
    let mut bbox: Option<[i16; 4]> = None;
    let (mut max_points, mut max_contours) = (0u16, 0u16);
    let (mut min_lsb, mut min_rsb, mut max_extent) = (i16::MAX, i16::MAX, i16::MIN);
    let advance_max = glyphs.iter().map(|g| g.advance).max().unwrap_or(0);
    for g in glyphs {
        loca.push(glyf.len() as u32);
        let points: Vec<&(i16, i16, bool)> = g.contours.iter().flatten().collect();
        let lsb = if points.is_empty() || points.len() > usize::from(u16::MAX) {
            0
        } else {
            let xs = points.iter().map(|p| p.0);
            let ys = points.iter().map(|p| p.1);
            let b = [
                xs.clone().min().unwrap_or(0),
                ys.clone().min().unwrap_or(0),
                xs.max().unwrap_or(0),
                ys.max().unwrap_or(0),
            ];
            bbox = Some(match bbox {
                None => b,
                Some(a) => [
                    a[0].min(b[0]),
                    a[1].min(b[1]),
                    a[2].max(b[2]),
                    a[3].max(b[3]),
                ],
            });
            max_points = max_points.max(points.len() as u16);
            max_contours = max_contours.max(g.contours.len().min(i16::MAX as usize) as u16);
            min_lsb = min_lsb.min(b[0]);
            min_rsb =
                min_rsb.min((i32::from(g.advance) - i32::from(b[2])).clamp(-32768, 32767) as i16);
            max_extent = max_extent.max(b[2]);
            write_glyph(&mut glyf, &g.contours, b);
            b[0]
        };
        while glyf.len() % 4 != 0 {
            glyf.push(0);
        }
        hmtx.extend(g.advance.to_be_bytes());
        hmtx.extend(lsb.to_be_bytes());
    }
    loca.push(glyf.len() as u32);
    let [x_min, y_min, x_max, y_max] = bbox.unwrap_or([0; 4]);
    if bbox.is_none() {
        (min_lsb, min_rsb, max_extent) = (0, 0, 0);
    }

    let mut head = Vec::with_capacity(54);
    head.extend(0x0001_0000u32.to_be_bytes()); // version
    head.extend(0x0001_0000u32.to_be_bytes()); // fontRevision
    head.extend(0u32.to_be_bytes()); // checkSumAdjustment, set below
    head.extend(0x5F0F_3CF5u32.to_be_bytes()); // magicNumber
    head.extend(0x0003u16.to_be_bytes()); // flags: baseline and lsb at 0
    head.extend(UNITS_PER_EM.to_be_bytes());
    head.extend([0u8; 16]); // created, modified
    for v in [x_min, y_min, x_max, y_max] {
        head.extend(v.to_be_bytes());
    }
    head.extend(0u16.to_be_bytes()); // macStyle
    head.extend(8u16.to_be_bytes()); // lowestRecPPEM
    head.extend(2i16.to_be_bytes()); // fontDirectionHint
    head.extend(1i16.to_be_bytes()); // indexToLocFormat: long
    head.extend(0i16.to_be_bytes()); // glyphDataFormat

    let mut hhea = Vec::with_capacity(36);
    hhea.extend(0x0001_0000u32.to_be_bytes());
    hhea.extend(header.ascender.to_be_bytes());
    hhea.extend(header.descender.to_be_bytes());
    hhea.extend(0i16.to_be_bytes()); // lineGap
    hhea.extend(advance_max.to_be_bytes());
    hhea.extend(min_lsb.to_be_bytes());
    hhea.extend(min_rsb.to_be_bytes());
    hhea.extend(max_extent.to_be_bytes());
    hhea.extend(1i16.to_be_bytes()); // caretSlopeRise
    hhea.extend(0i16.to_be_bytes()); // caretSlopeRun
    hhea.extend([0u8; 10]); // caretOffset, reserved
    hhea.extend(0i16.to_be_bytes()); // metricDataFormat
    hhea.extend(count.to_be_bytes()); // numberOfHMetrics

    let mut maxp = Vec::with_capacity(32);
    maxp.extend(0x0001_0000u32.to_be_bytes());
    maxp.extend(count.to_be_bytes());
    maxp.extend(max_points.to_be_bytes());
    maxp.extend(max_contours.to_be_bytes());
    maxp.extend([0u8; 4]); // maxCompositePoints, maxCompositeContours
    maxp.extend(2u16.to_be_bytes()); // maxZones
    maxp.extend([0u8; 18]); // twilight points to component depth

    let mut post = Vec::with_capacity(32);
    post.extend(0x0003_0000u32.to_be_bytes());
    post.extend(((header.italic_angle * 65536.0).round() as i32).to_be_bytes());
    post.extend((-(UNITS_PER_EM as i16) / 10).to_be_bytes()); // underlinePosition
    post.extend((UNITS_PER_EM as i16 / 20).to_be_bytes()); // underlineThickness
    post.extend(u32::from(header.fixed_pitch).to_be_bytes());
    post.extend([0u8; 16]);

    let loca: Vec<u8> = loca.iter().flat_map(|o| o.to_be_bytes()).collect();
    let name = name_table(&[(1, header.family), (6, header.postscript_name)]);
    let mut tables: Vec<(&[u8; 4], Vec<u8>)> = vec![
        (b"glyf", glyf),
        (b"head", head),
        (b"hhea", hhea),
        (b"hmtx", hmtx),
        (b"loca", loca),
        (b"maxp", maxp),
        (b"name", name),
        (b"post", post),
    ];
    tables.sort_by_key(|(tag, _)| **tag);
    sfnt(&mut tables)
}

/// A simple glyph: contour ends, no instructions, every point a flag and
/// two 16-bit deltas.
fn write_glyph(out: &mut Vec<u8>, contours: &[Vec<(i16, i16, bool)>], bbox: [i16; 4]) {
    let contours = &contours[..contours.len().min(i16::MAX as usize)];
    out.extend((contours.len() as i16).to_be_bytes());
    for v in bbox {
        out.extend(v.to_be_bytes());
    }
    let mut end = 0u16;
    for c in contours {
        end = end.wrapping_add(c.len() as u16);
        out.extend((end - 1).to_be_bytes());
    }
    out.extend(0u16.to_be_bytes()); // instructionLength
    let points: Vec<&(i16, i16, bool)> = contours.iter().flatten().collect();
    out.extend(points.iter().map(|p| u8::from(p.2)));
    let mut last = 0i16;
    for p in &points {
        out.extend(p.0.wrapping_sub(last).to_be_bytes());
        last = p.0;
    }
    last = 0;
    for p in &points {
        out.extend(p.1.wrapping_sub(last).to_be_bytes());
        last = p.1;
    }
}

/// A `name` table of Windows Unicode records.
fn name_table(names: &[(u16, &str)]) -> Vec<u8> {
    let strings: Vec<Vec<u8>> = (names.iter())
        .map(|(_, s)| s.encode_utf16().flat_map(u16::to_be_bytes).collect())
        .collect();
    let mut out = Vec::new();
    out.extend(0u16.to_be_bytes()); // format
    out.extend((names.len() as u16).to_be_bytes());
    out.extend((6 + 12 * names.len() as u16).to_be_bytes()); // stringOffset
    let mut offset = 0u16;
    for ((id, _), s) in names.iter().zip(&strings) {
        for v in [3u16, 1, 0x0409, *id, s.len() as u16, offset] {
            out.extend(v.to_be_bytes());
        }
        offset += s.len() as u16;
    }
    for s in strings {
        out.extend(s);
    }
    out
}

/// The table directory and the tables, each padded to four bytes, with
/// `head`'s checksum adjustment.
fn sfnt(tables: &mut [(&[u8; 4], Vec<u8>)]) -> Vec<u8> {
    let n = tables.len() as u16;
    let selector = 15 - n.leading_zeros() as u16;
    let range = (1u16 << selector) * 16;
    let mut out = Vec::new();
    out.extend(0x0001_0000u32.to_be_bytes());
    out.extend(n.to_be_bytes());
    out.extend(range.to_be_bytes());
    out.extend(selector.to_be_bytes());
    out.extend((n * 16 - range).to_be_bytes());
    let mut offset = 12 + 16 * tables.len();
    let mut head_at = None;
    for (tag, data) in tables.iter() {
        if *tag == b"head" {
            head_at = Some(offset);
        }
        out.extend(*tag);
        out.extend(checksum(data).to_be_bytes());
        out.extend((offset as u32).to_be_bytes());
        out.extend((data.len() as u32).to_be_bytes());
        offset += data.len().div_ceil(4) * 4;
    }
    for (_, data) in tables.iter() {
        out.extend(data.iter());
        while out.len() % 4 != 0 {
            out.push(0);
        }
    }
    if let Some(at) = head_at {
        let adjustment = 0xB1B0_AFBAu32.wrapping_sub(checksum(&out));
        out[at + 8..at + 12].copy_from_slice(&adjustment.to_be_bytes());
    }
    out
}

fn checksum(data: &[u8]) -> u32 {
    data.chunks(4).fold(0u32, |sum, chunk| {
        let mut word = [0u8; 4];
        word[..chunk.len()].copy_from_slice(chunk);
        sum.wrapping_add(u32::from_be_bytes(word))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use skia_safe::PathBuilder;

    #[test]
    fn a_square_and_a_curve_become_closed_contours_y_up() {
        let mut b = PathBuilder::new();
        b.move_to((0.0, 0.0))
            .line_to((100.0, 0.0))
            .line_to((100.0, 100.0))
            .line_to((0.0, 100.0))
            .close();
        b.move_to((0.0, 0.0))
            .quad_to((50.0, -50.0), (100.0, 0.0))
            .close();
        let c = contours(&b.detach());
        assert_eq!(
            c,
            vec![
                vec![
                    (0, 0, true),
                    (100, 0, true),
                    (100, -100, true),
                    (0, -100, true)
                ],
                vec![(0, 0, true), (50, 50, false), (100, 0, true)],
            ]
        );
    }

    #[test]
    fn a_cubic_is_split_into_quadratics_within_the_tolerance() {
        let c = [
            Point::new(0.0, 0.0),
            Point::new(0.0, 1000.0),
            Point::new(1000.0, 1000.0),
            Point::new(1000.0, 0.0),
        ];
        let quads = cubic_to_quads(c);
        assert!(quads.len() > 1, "{quads:?}");
        assert_eq!(quads.last().unwrap()[1], c[3]);
        // Every piece's midpoint is on the cubic, to the tolerance.
        let n = quads.len();
        let mut start = c[0];
        for (i, [q, end]) in quads.iter().enumerate() {
            let mid = (start + *q * 2.0 + *end) * 0.25;
            let t = (i as f32 + 0.5) / n as f32;
            let u = 1.0 - t;
            let on = c[0] * (u * u * u)
                + c[1] * (3.0 * u * u * t)
                + c[2] * (3.0 * u * t * t)
                + c[3] * (t * t * t);
            assert!(
                (mid - on).length() <= CUBIC_TOLERANCE,
                "{i}: {mid:?} {on:?}"
            );
            start = *end;
        }
    }

    #[test]
    fn the_font_is_a_well_formed_sfnt() {
        let glyphs = vec![
            Glyph::default(),
            Glyph {
                contours: vec![vec![(0, 0, true), (500, 0, true), (250, 700, true)]],
                advance: 600,
            },
        ];
        let header = Header {
            postscript_name: "Test-Regular",
            family: "Test",
            ascender: 1800,
            descender: -400,
            italic_angle: 0.0,
            fixed_pitch: false,
        };
        let font = truetype(&glyphs, &header);
        assert_eq!(&font[..4], &[0, 1, 0, 0]);
        assert_eq!(u16::from_be_bytes([font[4], font[5]]), 8, "eight tables");
        // The whole font sums to the magic number.
        assert_eq!(checksum(&font), 0xB1B0_AFBA);
        assert_eq!(font, truetype(&glyphs, &header), "deterministic");
        // glyf: the triangle, after the empty .notdef.
        let table = |tag: &[u8; 4]| {
            let i = (0..8)
                .find(|i| &font[12 + 16 * i..16 + 16 * i] == tag)
                .unwrap();
            let r = &font[12 + 16 * i..28 + 16 * i];
            let off = u32::from_be_bytes([r[8], r[9], r[10], r[11]]) as usize;
            let len = u32::from_be_bytes([r[12], r[13], r[14], r[15]]) as usize;
            &font[off..off + len]
        };
        let glyf = table(b"glyf");
        assert_eq!(&glyf[..10], &[0, 1, 0, 0, 0, 0, 1, 244, 2, 188]);
        let loca = table(b"loca");
        assert_eq!(&loca[..8], &[0, 0, 0, 0, 0, 0, 0, 0], ".notdef is empty");
        let hmtx = table(b"hmtx");
        assert_eq!(&hmtx[4..6], &600u16.to_be_bytes());
    }
}
