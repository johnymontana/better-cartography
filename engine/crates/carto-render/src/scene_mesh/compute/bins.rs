//! Two passes over the same grid build compact face lists without per-cell
//! growth. A one-pixel guard keeps binning out of the coverage decision.
use super::{RenderError, SurfaceGrid, check, gpu};

const SIDE: usize = 16;
const MAX_REFERENCES: u32 = 1_600_000;
const MAX_PER_BIN: u32 = 1024;

pub(super) struct Bins {
    pub words: Vec<u32>,
    pub columns: u32,
    pub triangles: u32,
}

pub(super) fn build(
    grid: SurfaceGrid<'_>,
    film: &[[f32; 4]],
    width: u32,
    height: u32,
    cancelled: &dyn Fn() -> bool,
) -> Result<Bins, RenderError> {
    let columns = (width as usize).div_ceil(SIDE);
    let rows = (height as usize).div_ceil(SIDE);
    let count = columns * rows;
    let mut offsets = vec![0u32; count + 1];
    let mut words = Vec::new();
    let mut triangles = 0;
    for pass in 0..2 {
        let mut references = 0;
        let mut candidates = 0u64;
        for row in 0..grid.height - 1 {
            check(cancelled)?;
            for col in 0..grid.width - 1 {
                let a = (row * grid.width + col) as usize;
                let sw = a + grid.width as usize;
                let se = sw + 1;
                if [a, a + 1, sw, se]
                    .iter()
                    .any(|&i| grid.elevations_m[i].is_none())
                {
                    continue;
                }
                let first = 2 * (row * (grid.width - 1) + col);
                for (id, b, c) in [(first, a + 1, se), (first + 1, se, sw)] {
                    if pass == 0 {
                        triangles += 1;
                    }
                    let span = |axis: usize, limit: u32| {
                        let [x, y, z] = [a, b, c].map(|i| film[i][axis]);
                        let lo = ((x.min(y).min(z) - 1.) as u32).min(limit);
                        let hi = ((x.max(y).max(z) + 1.).ceil() as u32).min(limit);
                        lo as usize..hi as usize
                    };
                    let xs = span(0, width);
                    let ys = span(1, height);
                    if xs.is_empty() || ys.is_empty() {
                        continue;
                    }
                    let bx = xs.start / SIDE..xs.end.div_ceil(SIDE);
                    let by = ys.start / SIDE..ys.end.div_ceil(SIDE);
                    if pass == 0 {
                        // Every pixel of a touched bin evaluates the face,
                        // including pixels outside its axis-aligned bounds.
                        let w = (bx.end * SIDE).min(width as usize) - bx.start * SIDE;
                        let h = (by.end * SIDE).min(height as usize) - by.start * SIDE;
                        candidates += (w * h) as u64;
                        if candidates > 64 * 1024 * 1024 {
                            return Err(gpu(
                                "Projected terrain exceeds the Metal preview work limit",
                            ));
                        }
                    }
                    for y in by {
                        for x in bx.clone() {
                            let slot = &mut offsets[y * columns + x];
                            if pass == 0 {
                                if *slot >= MAX_PER_BIN || references >= MAX_REFERENCES {
                                    return Err(gpu(
                                        "Too many overlapping faces in the Metal preview",
                                    ));
                                }
                                references += 1;
                            } else {
                                words[*slot as usize] = id;
                            }
                            *slot += 1;
                        }
                    }
                }
            }
        }
        if pass == 0 {
            if triangles == 0 {
                return Err(RenderError::Geometry(
                    "No unbroken terrain cells in this crop.".into(),
                ));
            }
            // First count+1 words are absolute offsets, followed by face IDs.
            let mut start = (count + 1) as u32;
            for value in &mut offsets {
                let length = *value;
                *value = start;
                start += length;
            }
            words = vec![0; start as usize];
            words[..=count].copy_from_slice(&offsets);
        }
    }
    Ok(Bins {
        words,
        columns: columns as u32,
        triangles,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grid<'a>(
        width: u32,
        height: u32,
        samples: &'a [Option<f32>],
        rgba: &'a [u8],
    ) -> SurfaceGrid<'a> {
        SurfaceGrid {
            width,
            height,
            elevations_m: samples,
            rgba,
            west_m: 0.,
            north_m: 0.,
            step_m: 1.,
            baked: true,
        }
    }

    #[test]
    fn bins_keep_original_half_cell_ids_and_guard_a_partial_last_bin() {
        // NW is missing. The first valid cell straddles the 16-pixel
        // boundary. Its two halves retain indices 2 and 3 in both bins.
        let mut samples = [Some(1.); 8];
        samples[0] = None;
        let grid = grid(4, 2, &samples, &[255; 32]);
        let film = std::array::from_fn::<_, 8, _>(|i| {
            [(i % 4) as f32 * 10., (i / 4) as f32 * 10., 0., 0.]
        });
        let bins = build(grid, &film, 29, 12, &|| false).unwrap();
        assert_eq!((bins.columns, bins.triangles), (2, 4));
        assert_eq!(bins.words, [3, 5, 9, 2, 3, 2, 3, 4, 5]);
    }

    #[test]
    fn work_limit_charges_every_pixel_in_the_touched_bins() {
        let samples = vec![Some(1.); 257 * 257];
        let colors = vec![255; samples.len() * 4];
        let grid = grid(257, 257, &samples, &colors);
        let film = (0..samples.len())
            .map(|i| {
                [
                    960. + (i % 257) as f32 * 7.4 - 947.2,
                    540. + (i / 257) as f32 * 3.7 - 473.6,
                    0.,
                    0.,
                ]
            })
            .collect::<Vec<_>>();
        assert!(
            matches!(build(grid, &film, 1920, 1080, &|| false), Err(RenderError::Gpu(e)) if e.contains("work limit"))
        );
    }

    #[test]
    fn dense_overlap_refuses_the_whole_frame_without_truncation() {
        // 24 × 24 cells produce 1152 candidates in one 16 × 16 bin.
        let grid = grid(25, 25, &[Some(1.); 625], &[255; 2500]);
        let film = std::array::from_fn::<_, 625, _>(|i| {
            [(i % 25) as f32 / 2., (i / 25) as f32 / 2., 0., 0.]
        });
        assert!(
            matches!(build(grid, &film, 16, 16, &|| false), Err(RenderError::Gpu(e)) if e.contains("overlapping"))
        );
    }

    #[test]
    fn cancellation_during_the_second_pass_discards_the_index() {
        let grid = grid(2, 2, &[Some(1.); 4], &[255; 16]);
        let count = std::cell::Cell::new(0);
        let result = build(grid, &[[1.; 4]; 4], 16, 16, &|| {
            count.set(count.get() + 1);
            count.get() == 2
        });
        assert!(matches!(result, Err(RenderError::Build(_))));
    }
}
