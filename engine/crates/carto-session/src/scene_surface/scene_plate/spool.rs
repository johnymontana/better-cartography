//! Anonymous, immediately unlinked file. A single guarded tile is in
//! flight. No page-sized colour, depth, ID or tile array is retained.
use super::*;
use carto_core::scene_mesh::{PreparedPlate, SurfaceGrid};
use std::{borrow::Cow, fs::File, os::unix::fs::FileExt};

const GUARD: u32 = 2;

pub(super) struct Plate {
    file: File,
    pub(super) film: [u32; 2],
    pub(super) tiles: u32,
}

fn disk(e: std::io::Error) -> SessionError {
    invalid(format!(
        "Cannot stage the private terrain proof. Check temporary disk space and retry. {e}"
    ))
}

impl SceneSurface {
    /// Settled page frames with lettering and print proofs need identical
    /// heights and coverage. Only the raster film and marker size differ.
    pub(crate) fn prepare_page_mesh(
        &self,
        frame: &Frame,
        ppi: f64,
        tile: [u32; 2],
        control: &TerrainReadControl,
    ) -> Result<(PreparedPlate, carto_terrain::TerrainMemoryReservation), SessionError> {
        control.check_cancelled()?;
        let cells = u64::from(self.width) * u64::from(self.height);
        let scratch = PreparedPlate::scratch_bytes(cells, tile).map_err(invalid)?;
        let neutral = if frame.pose.show_colors { 0 } else { 4 * cells };
        let hold = control.reserve_bytes(scratch + neutral)?;
        let rgba = if frame.pose.show_colors {
            Cow::Borrowed(self.rgba.as_slice())
        } else {
            let mut pixels = Vec::with_capacity(self.heights_m.len() * 4);
            for row in self.heights_m.chunks(self.width as usize) {
                control.check_cancelled()?;
                for z in row {
                    pixels.extend_from_slice(if z.is_some() {
                        &[172, 172, 172, 255]
                    } else {
                        &[0; 4]
                    });
                }
            }
            Cow::Owned(pixels)
        };
        let grid = SurfaceGrid {
            width: self.width,
            height: self.height,
            west_m: self.easting_m,
            north_m: self.northing_m,
            step_m: self.resolution_m * f64::from(self.stride),
            elevations_m: &self.heights_m,
            rgba: &rgba,
            baked: self.textures.is_some() && frame.pose.show_colors,
        };
        let cancelled = || control.check_cancelled().is_err();
        let failed = |e: String| {
            if cancelled() {
                SessionError::Cancelled
            } else {
                invalid(e)
            }
        };
        let marker_radius = if self
            .features
            .iter()
            .any(|f| matches!(f.path, SourcePath::Point(_) | SourcePath::MultiPoint(_)))
        {
            (ppi * 2.5 / 72.).round().max(1.) as u32
        } else {
            1
        };
        let plate = PreparedPlate::new_with_features(
            grid,
            frame.pose.camera,
            frame.size,
            &self.features,
            frame.pose.crop,
            cancelled,
        )
        .and_then(|p| p.with_marker_radius(marker_radius))
        .map_err(failed)?;
        if plate.triangles() == 0 {
            return Err(invalid(
                "No supported terrain triangles in the approved crop.",
            ));
        }
        Ok((plate, hold))
    }
}

impl Plate {
    pub(super) fn build(
        surface: &SceneSurface,
        frame: &Frame,
        ppi: f64,
        tile: u32,
        control: &TerrainReadControl,
        progress: &impl Fn(u64, u64) -> bool,
    ) -> Result<Self, SessionError> {
        control.check_cancelled()?;
        let [w, h] = frame.size;
        let root = std::env::temp_dir();
        let bytes = 4 * u64::from(w) * u64::from(h);
        crate::acquisition::checkpoint::require_space(&root, bytes).map_err(disk)?;
        let file = tempfile::tempfile_in(root).map_err(disk)?;
        file.set_len(bytes).map_err(disk)?;
        let (plate, _hold) =
            surface.prepare_page_mesh(frame, ppi, [tile + 2 * GUARD; 2], control)?;
        let cancelled = || control.check_cancelled().is_err();
        let failed = |e: String| {
            if cancelled() {
                SessionError::Cancelled
            } else {
                invalid(e)
            }
        };
        let total = u64::from(w.div_ceil(tile)) * u64::from(h.div_ceil(tile));
        let mut count = 0;
        let mut painted = false;
        for y in (0..h).step_by(tile as usize) {
            for x in (0..w).step_by(tile as usize) {
                if !progress(count, total) {
                    return Err(SessionError::Cancelled);
                }
                control.check_cancelled()?;
                let width = (w - x).min(tile);
                let height = (h - y).min(tile);
                let left = x.saturating_sub(GUARD);
                let top = y.saturating_sub(GUARD);
                let tw = (x + width + GUARD).min(w) - left;
                let th = (y + height + GUARD).min(h) - top;
                let result = plate
                    .resolve([left, top, tw, th], cancelled)
                    .map_err(failed)?;
                if result.dimensions() != [tw, th] || result.rgba.len() != (tw * th * 4) as usize {
                    return Err(invalid(
                        "The terrain rasterizer returned an incomplete tile.",
                    ));
                }
                for r in 0..height {
                    if r.is_multiple_of(32) {
                        control.check_cancelled()?;
                    }
                    let start = (((y - top + r) * tw + (x - left)) * 4) as usize;
                    let line = &result.rgba[start..start + width as usize * 4];
                    painted = painted || line.chunks_exact(4).any(|pixel| pixel[3] != 0);
                    let offset = 4 * (u64::from(y + r) * u64::from(w) + u64::from(x));
                    file.write_all_at(line, offset).map_err(disk)?;
                }
                count += 1;
            }
        }
        control.check_cancelled()?;
        if !painted {
            return Err(invalid(
                "No visible terrain samples on the requested plate. Check the camera and crop.",
            ));
        }
        file.sync_data().map_err(disk)?;
        if !progress(count, total) {
            return Err(SessionError::Cancelled);
        }
        Ok(Self {
            file,
            film: frame.size,
            tiles: count as u32,
        })
    }

    /// Window on a fixed display lattice, with scale independent of window
    /// origin. At 1:1 every row is an exact read of the original RGBA bytes.
    pub(super) fn read(
        &self,
        window: [u32; 4],
        lattice: [u32; 2],
        control: &TerrainReadControl,
    ) -> Result<ImagePixels, SessionError> {
        let [x, y, w, h] = window;
        let [columns, rows] = lattice;
        let [sw, sh] = self.film;
        let area = u64::from(w) * u64::from(h);
        if area == 0
            || area > crate::page_export::MAX_FRAME_TERRAIN_PIXELS
            || columns > sw
            || rows > sh
            || x.checked_add(w).is_none_or(|end| end > columns)
            || y.checked_add(h).is_none_or(|end| end > rows)
        {
            return Err(invalid("Use a smaller page tile or a bounded proof crop."));
        }
        // Own the output and allow two renderer copies through replay.
        let hold = control.reserve_bytes(area * 12 + 256)?;
        let mut out = vec![0u8; (area * 4) as usize];
        if self.film == lattice {
            for (r, line) in out.chunks_exact_mut(4 * w as usize).enumerate() {
                control.check_cancelled()?;
                self.file
                    .read_exact_at(
                        line,
                        4 * ((u64::from(y) + r as u64) * u64::from(sw) + u64::from(x)),
                    )
                    .map_err(disk)?;
            }
        } else {
            let _scratch = control.reserve_bytes(u64::from(sw) * 8)?;
            let mut pair = vec![0u8; sw as usize * 8];
            let index = |i: u32, src: u32, dst: u32| {
                let f = ((f64::from(i) + 0.5) * f64::from(src) / f64::from(dst) - 0.5)
                    .clamp(0., f64::from(src - 1));
                let base = f.floor() as usize;
                (base, (base + 1).min(src as usize - 1), f.fract())
            };
            for (r, line) in out.chunks_exact_mut(4 * w as usize).enumerate() {
                control.check_cancelled()?;
                let (a, b, fy) = index(y + r as u32, sh, rows);
                for (source, buf) in [a, b]
                    .into_iter()
                    .zip(pair.chunks_exact_mut(sw as usize * 4))
                {
                    self.file
                        .read_exact_at(buf, 4 * source as u64 * u64::from(sw))
                        .map_err(disk)?;
                }
                for (col, pixel) in line.chunks_exact_mut(4).enumerate() {
                    let (l, r, fx) = index(x + col as u32, sw, columns);
                    let mut sum = [0.; 4];
                    for (j, dy) in [(0, 1. - fy), (sw as usize, fy)] {
                        for (i, dx) in [(l, 1. - fx), (r, fx)] {
                            let src = &pair[4 * (j + i)..];
                            let weight = dy * dx * f64::from(src[3]);
                            sum[3] += weight;
                            for c in 0..3 {
                                sum[c] += weight * f64::from(src[c]);
                            }
                        }
                    }
                    pixel[3] = sum[3].round() as u8;
                    if pixel[3] != 0 {
                        for c in 0..3 {
                            pixel[c] = (sum[c] / sum[3]).round() as u8;
                        }
                    }
                }
            }
        }
        control.check_cancelled()?;
        Ok(ImagePixels::with_terrain_owner(
            out,
            Arc::new(hold),
            TerrainQuality::Preview,
        ))
    }
}
