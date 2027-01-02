//! Format 1.0 feature-id tiles (PM-14, PM-15). The grid origin is the
//! sheet's top left. Each 512-cell tile has its own raw DEFLATE stream.
use flate2::{Compression, Decompress, FlushDecompress, Status, write::DeflateEncoder};
use std::io::Write;
use thiserror::Error;

pub const SIDE: u32 = super::tiles::TILE_PX;

#[derive(Debug, Error)]
pub enum GridError {
    #[error("invalid id-grid dimensions")]
    Dimensions,
    #[error("invalid id-grid DEFLATE stream")]
    Stream,
    #[error("id-grid runs must fill one tile exactly")]
    Runs,
    #[error("invalid id-grid query")]
    Query,
}

type Result<T> = std::result::Result<T, GridError>;

fn cells(width: u32, height: u32) -> Result<usize> {
    if !(1..=SIDE).contains(&width) || !(1..=SIDE).contains(&height) {
        return Err(GridError::Dimensions);
    }
    Ok((width * height) as usize)
}

/// Row-major, no row delimiters. A run may cross rows within a tile.
pub fn encode(width: u32, height: u32, ids: &[u32]) -> Result<Vec<u8>> {
    if ids.len() != cells(width, height)? {
        return Err(GridError::Dimensions);
    }
    let mut runs = Vec::new();
    let mut i = 0;
    while i < ids.len() {
        let start = i;
        let id = ids[i];
        i += 1;
        while i < ids.len() && ids[i] == id {
            i += 1;
        }
        runs.extend(((i - start) as u32).to_le_bytes());
        runs.extend(id.to_le_bytes());
    }
    let mut encoder = DeflateEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(&runs).map_err(|_| GridError::Stream)?;
    encoder.finish().map_err(|_| GridError::Stream)
}

pub fn decode(width: u32, height: u32, bytes: &[u8]) -> Result<Vec<u32>> {
    let total = cells(width, height)?;
    if bytes.len() > super::tiles::MAX_TILE_BYTES {
        return Err(GridError::Stream);
    }
    // Worst case is a one-cell run per pixel, plus one byte to detect overflow.
    let mut buf = vec![0; total * 8 + 1];
    let mut decoder = Decompress::new(false);
    let end = decoder
        .decompress(bytes, &mut buf, FlushDecompress::Finish)
        .map_err(|_| GridError::Stream)?;
    if end != Status::StreamEnd || decoder.total_in() != bytes.len() as u64 {
        return Err(GridError::Stream);
    }
    let (runs, tail) = buf[..decoder.total_out() as usize].as_chunks::<8>();
    if !tail.is_empty() {
        return Err(GridError::Runs);
    }
    let mut ids = Vec::with_capacity(total);
    for run in runs {
        let (length, value) = run.split_at(4);
        let n = u32::from_le_bytes(length.try_into().expect("four-byte run length"));
        let id = u32::from_le_bytes(value.try_into().expect("four-byte feature id"));
        let n = n as usize;
        if n == 0 || n > total - ids.len() {
            return Err(GridError::Runs);
        }
        ids.resize(ids.len() + n, id);
    }
    if ids.len() != total {
        return Err(GridError::Runs);
    }
    Ok(ids)
}

/// Nearest ink in one layer. Coordinates and radius are in **grid cells**.
/// A zero-radius probe reads the containing cell. A touch radius compares
/// cell centres, breaking exact ties in favour of the later row-major cell.
#[derive(Debug)]
pub struct Search {
    point: [f64; 2],
    radius: f64,
    best: Option<Ink>,
}

#[derive(Debug)]
struct Ink {
    distance: f64,
    row: u32,
    col: u32,
    id: u32,
}

impl Search {
    pub fn new(point: [f64; 2], radius: f64) -> Result<Self> {
        if !radius.is_finite() || radius < 0. || point.iter().any(|v| !v.is_finite() || *v < 0.) {
            return Err(GridError::Query);
        }
        Ok(Self {
            point,
            radius,
            best: None,
        })
    }

    /// Inclusive tile address bounds [min_col,min_row,max_col,max_row].
    pub fn tile_range(&self) -> [u32; 4] {
        let [x, y] = self.point;
        let tile = |v: f64| (v.floor() as u32) / SIDE;
        [
            tile(x - self.radius),
            tile(y - self.radius),
            tile(x + self.radius),
            tile(y + self.radius),
        ]
    }

    /// Include one additional tile, in any visitation order.
    pub fn consider(&mut self, tile: [u32; 2], size: [u32; 2], ids: &[u32]) -> Result<()> {
        let [width, height] = size;
        if ids.len() != cells(width, height)? || tile.iter().any(|t| *t > u32::MAX / SIDE) {
            return Err(GridError::Dimensions);
        }
        let [x, y] = self.point;
        let [x0, y0] = tile.map(|v| v * SIDE);
        let limit = self.radius * self.radius;
        for (i, id) in ids.iter().copied().enumerate() {
            if id == 0 {
                continue;
            }
            let col = x0 + i as u32 % width;
            let row = y0 + i as u32 / width;
            let dx = f64::from(col) + 0.5 - x;
            let dy = f64::from(row) + 0.5 - y;
            let distance = dx * dx + dy * dy;
            let hit = if self.radius == 0. {
                x.floor() == f64::from(col) && y.floor() == f64::from(row)
            } else {
                distance <= limit
            };
            if hit
                && self.best.as_ref().is_none_or(|old| {
                    distance < old.distance
                        || (distance == old.distance && (row, col) > (old.row, old.col))
                })
            {
                self.best = Some(Ink {
                    distance,
                    row,
                    col,
                    id,
                });
            }
        }
        Ok(())
    }
    pub fn fid(&self) -> Option<u32> {
        self.best.as_ref().map(|ink| ink.id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    #[test]
    fn rows_share_a_run_and_ids_are_little_endian() {
        let ids = [0, 0x11223344, 0x11223344, 0x11223344];
        let bytes = encode(2, 2, &ids).unwrap();
        let mut plain = Vec::new();
        flate2::read::DeflateDecoder::new(bytes.as_slice())
            .read_to_end(&mut plain)
            .unwrap();
        assert_eq!(
            plain,
            [1, 0, 0, 0, 0, 0, 0, 0, 3, 0, 0, 0, 0x44, 0x33, 0x22, 0x11]
        );
        assert_eq!(decode(2, 2, &bytes).unwrap(), ids);
    }

    #[test]
    fn bounds_apply_before_and_after_inflate() {
        let bytes = encode(2, 1, &[1, 2]).unwrap();
        assert!(decode(u32::MAX, 1, &bytes).is_err());
        assert!(decode(2, 0, &bytes).is_err());
        assert!(decode(1, 1, &bytes).is_err());
        assert!(decode(3, 1, &bytes).is_err());
        assert!(decode(2, 1, &bytes[..bytes.len() - 1]).is_err());
        let mut trailing = bytes;
        trailing.push(0);
        assert!(decode(2, 1, &trailing).is_err());
        for n in [0u32, u32::MAX] {
            let mut writer = DeflateEncoder::new(Vec::new(), Compression::default());
            writer.write_all(&n.to_le_bytes()).unwrap();
            writer.write_all(&7u32.to_le_bytes()).unwrap();
            assert!(decode(1, 1, &writer.finish().unwrap()).is_err());
        }
    }

    #[test]
    fn centre_distance_and_ties_cross_the_tile_edge() {
        let mut search = Search::new([512., 0.5], 0.5).unwrap();
        assert_eq!(search.tile_range(), [0, 0, 1, 0]);
        let mut first = vec![0; 512];
        first[511] = 11;
        search.consider([1, 0], [1, 1], &[12]).unwrap();
        search.consider([0, 0], [512, 1], &first).unwrap();
        assert_eq!(search.fid(), Some(12));
        let mut direct = Search::new([511.99, 0.01], 0.).unwrap();
        direct.consider([0, 0], [512, 1], &first).unwrap();
        assert_eq!(direct.fid(), Some(11));
        let mut miss = Search::new([511.99, 0.01], 0.1).unwrap();
        miss.consider([0, 0], [512, 1], &first).unwrap();
        assert_eq!(miss.fid(), None);
    }
}
