//! Synthetic pixel test patterns. Each sample has a known independent
//! all-on colour, with fractional coverage at the frame boundary.
use super::pixels;
use anyhow::Result;

type Rgba = [u8; 4];
const CLEAR: Rgba = [0; 4];
const PAPER: Rgba = [244, 239, 218, 255];
const INK: Rgba = [36, 61, 60, 255];
const RIVER: Rgba = [46, 133, 157, 255];
const MARK: Rgba = [185, 65, 34, 255];

#[derive(Default)]
pub(super) struct Bands {
    pub base: Vec<u8>,
    pub water: Vec<u8>,
    pub mark: Vec<u8>,
    pub mask: Vec<u8>,
    pub border: Vec<u8>,
}

pub(super) fn ford(x: f64, y: f64) -> bool {
    (x - 22.).hypot(y - 12.) <= 0.75
}

fn label(x: f64, y: f64) -> bool {
    const GLYPHS: [[u8; 7]; 4] = [
        [31, 16, 16, 30, 16, 16, 16],
        [14, 17, 17, 17, 17, 17, 14],
        [30, 17, 17, 30, 20, 18, 17],
        [30, 17, 17, 17, 17, 17, 30],
    ];
    if x < 23.5 || y < 9.0 {
        return false;
    }
    let i = ((x - 23.5) * 4.) as usize;
    let j = ((y - 9.) * 4.) as usize;
    i < 24 && j < 7 && i % 6 < 5 && GLYPHS[i / 6][j] & (16 >> (i % 6)) != 0
}

// Integer palettes, anchored at the same sheet positions at every density.
fn landscape(x: f64, y: f64) -> (Rgba, Rgba, Rgba) {
    let radius = ((x - 7.) * 0.75).hypot(y - 6.) + (y * 0.7).sin() * 0.4;
    let ridge = (x - 38.).hypot((y - 23.) * 0.8) + (x * 0.8).sin() * 0.4;
    let height = radius.min(ridge);
    let mut base = match (height / 3.) as u32 {
        0 => [135, 166, 128, 255],
        1 => [170, 189, 143, 255],
        2 => [194, 207, 163, 255],
        3 => [217, 221, 187, 255],
        _ => PAPER,
    };
    if height % 1.5 < 0.08 && height < 14. {
        base = [160, 162, 125, 255];
    }
    let dy = (y - 12. - 3.3 * ((x - 22.) * 0.32).sin() - 0.20 * (x - 22.)).abs();
    let water = if dy < 0.73 {
        RIVER
    } else if dy < 1.04 {
        [138, 198, 210, 255]
    } else {
        CLEAR
    };
    let mut mark = if ford(x, y) {
        MARK
    } else if (x - 22.).hypot(y - 12.) < 1.02 {
        PAPER
    } else {
        CLEAR
    };
    if label(x, y) {
        mark = INK;
    }
    (base, water, mark)
}

impl Bands {
    pub(super) fn sample(&mut self, x: f64, y: f64, groups: bool, page: bool) {
        let inset = page && (28.0..43.0).contains(&x) && (1.0..9.0).contains(&y);
        let (base, water, mark) = if inset {
            landscape((x - 28.) * 44. / 15., (y - 1.) * 3.)
        } else {
            landscape(x, y)
        };
        let edge = if inset {
            (x - 28.).min(43. - x).min(y - 1.).min(9. - y)
        } else {
            x.min(44. - x).min(y).min(24. - y)
        };
        let border = if edge < 0.16 { INK } else { CLEAR };
        if groups {
            self.base.extend(base);
            self.water.extend(water);
            self.mark.extend(mark);
            self.mask
                .push(((edge - 0.35) * 255.).clamp(0., 255.).round() as u8);
            self.border.extend(border);
        } else {
            let all_on = [border, mark, water, base]
                .into_iter()
                .find(|colour| colour[3] == 255)
                .unwrap();
            self.base.extend(all_on);
        }
    }
}

pub(super) fn swatch() -> Result<Vec<u8>> {
    let mut rgba = Vec::new();
    for y in 0..84 {
        for x in 0..132 {
            let pixel = if (x - 66_i32).pow(2) + (y - 42_i32).pow(2) < 17 * 17 {
                MARK
            } else {
                PAPER
            };
            rgba.extend(pixel);
        }
    }
    pixels::encode_png(132, 84, &rgba)
}

/// Compare the decoded PNG to one direct evaluation of the synthetic map.
/// Do not use the reference compositor to form the expected colour.
#[test]
fn direct_ink_matches_decoded_tiles_in_every_visibility_state() -> Result<()> {
    use carto_core::schema::published::compose::check_lossless;
    use std::{collections::HashSet, io::Cursor, path::Path};
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../testdata/published-map/groups.bcmap");
    let reader = crate::Reader::open(&path)?;
    for level in &reader.manifest().sheets[0].levels {
        for bits in 0..4 {
            let mut hidden = HashSet::new();
            if bits & 1 != 0 {
                hidden.insert(String::from("water"));
            }
            if bits & 2 != 0 {
                hidden.insert(String::from("crossings"));
            }
            let bytes = reader.render(1, level.level, None, &hidden)?;
            let mut png = png::Decoder::new(Cursor::new(bytes)).read_info()?;
            let [w, h] = level.size_px;
            let mut actual = vec![0; (w * h * 3) as usize];
            let info = png.next_frame(&mut actual)?;
            assert_eq!([info.width, info.height], [w, h]);
            let mut expected = Vec::with_capacity(actual.len());
            for row in 0..h {
                for col in 0..w {
                    let x = (f64::from(col) + 0.5) / level.px_per_unit;
                    let y = (f64::from(row) + 0.5) / level.px_per_unit;
                    let (paper, river, mark) = landscape(x, y);
                    let edge = x.min(44. - x).min(y).min(24. - y);
                    let coverage = (edge - 0.35).clamp(0., 1.);
                    let ink = if bits & 2 == 0 && mark[3] != 0 {
                        mark
                    } else if bits & 1 == 0 && river[3] != 0 {
                        river
                    } else {
                        paper
                    };
                    for c in 0..3 {
                        expected.push(if edge < 0.16 {
                            INK[c]
                        } else {
                            (coverage * f64::from(ink[c]) + (1. - coverage) * f64::from(paper[c]))
                                .round() as u8
                        });
                    }
                }
            }
            let opaque = |rgb: &[u8]| {
                rgb.chunks_exact(3)
                    .flat_map(|v| [v[0], v[1], v[2], 255])
                    .collect::<Vec<u8>>()
            };
            check_lossless(&opaque(&expected), &opaque(&actual))?;
        }
    }
    Ok(())
}
