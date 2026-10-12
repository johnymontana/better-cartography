//! Bounded disk topology for marching squares. Endpoint identity is an integer
//! grid edge, never approximate XY. External sorting uses fixed fan-in and
//! bounded chunks; only one completed feature is held in memory at a time.
use std::cmp::Ordering;
use std::collections::BinaryHeap;
use std::fs::{File, OpenOptions};
use std::io::{BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use carto_terrain::contours::{
    ContourEdge, ContourSegment, canonicalize_line, normalize_retraced_chain,
};
use carto_terrain::{TerrainMemoryReservation, TerrainReadControl, TerrainReadError};

type Result<T> = std::result::Result<T, TerrainReadError>;
const CHUNK: usize = 32_768;
const FAN_IN: usize = 32;
const NONE: u64 = u64::MAX;
const SEGMENT_BYTES: u64 = 56;
fn io(e: std::io::Error) -> TerrainReadError {
    TerrainReadError::Io(e.to_string())
}
fn fail(s: &str) -> TerrainReadError {
    TerrainReadError::InvalidSource(s.into())
}

#[derive(Debug, Clone)]
struct Endpoint {
    edge: ContourEdge,
    segment: u64,
    end: u8,
    point: [f64; 2],
}
impl PartialEq for Endpoint {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}
impl Eq for Endpoint {}
impl PartialOrd for Endpoint {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for Endpoint {
    fn cmp(&self, other: &Self) -> Ordering {
        self.edge
            .cmp(&other.edge)
            .then(self.segment.cmp(&other.segment))
            .then(self.end.cmp(&other.end))
    }
}
impl Endpoint {
    fn write(&self, out: &mut impl Write) -> Result<()> {
        out.write_all(&self.edge.level.to_le_bytes()).map_err(io)?;
        out.write_all(&[self.edge.axis]).map_err(io)?;
        out.write_all(&self.edge.x.to_le_bytes()).map_err(io)?;
        out.write_all(&self.edge.y.to_le_bytes()).map_err(io)?;
        out.write_all(&self.segment.to_le_bytes()).map_err(io)?;
        out.write_all(&[self.end]).map_err(io)?;
        out.write_all(&self.point[0].to_le_bytes()).map_err(io)?;
        out.write_all(&self.point[1].to_le_bytes()).map_err(io)
    }
    fn read(input: &mut impl Read) -> Result<Option<Self>> {
        let mut bytes = [0_u8; 50];
        let n = input.read(&mut bytes[..1]).map_err(io)?;
        if n == 0 {
            return Ok(None);
        }
        input.read_exact(&mut bytes[1..]).map_err(io)?;
        let int = |offset| {
            u64::from_le_bytes(bytes[offset..offset + 8].try_into().expect("fixed record"))
        };
        Ok(Some(Self {
            edge: ContourEdge {
                level: int(0) as i64,
                axis: bytes[8],
                x: int(9) as i64,
                y: int(17) as i64,
            },
            segment: int(25),
            end: bytes[33],
            point: [f64::from_bits(int(34)), f64::from_bits(int(42))],
        }))
    }
}
#[derive(Eq, PartialEq)]
struct Head {
    endpoint: Endpoint,
    reader: usize,
}
impl Ord for Head {
    fn cmp(&self, other: &Self) -> Ordering {
        other
            .endpoint
            .cmp(&self.endpoint)
            .then(other.reader.cmp(&self.reader))
    }
}
impl PartialOrd for Head {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

pub(crate) struct ContourSpool {
    directory: tempfile::TempDir,
    segments: BufWriter<File>,
    links: BufWriter<File>,
    pending: Vec<Endpoint>,
    chunks: Vec<PathBuf>,
    count: u64,
    max_segments: u64,
    max_points: usize,
    max_disk_bytes: u64,
    control: TerrainReadControl,
    _memory: TerrainMemoryReservation,
}
impl ContourSpool {
    pub fn new(
        control: &TerrainReadControl,
        max_segments: u64,
        max_points: usize,
        max_disk_bytes: u64,
    ) -> Result<Self> {
        if max_segments == 0 || max_segments > 10_000_000 || !(4..=1_000_000).contains(&max_points)
        {
            return Err(fail(
                "contour limits require 1–10000000 segments and 4–1000000 points per feature",
            ));
        }
        // Two chunk vectors during sorting, fan-in readers/heap, buffered files,
        // and at most 611 bounded chunk paths. This is job memory, not OS cache.
        let memory = control.reserve_bytes(8 * 1024 * 1024)?;
        let directory = tempfile::Builder::new()
            .prefix("carto-contour-spool-")
            .tempdir()
            .map_err(io)?;
        let segments = BufWriter::new(File::create(directory.path().join("segments")).map_err(io)?);
        let links = BufWriter::new(File::create(directory.path().join("links")).map_err(io)?);
        let mut pending = Vec::new();
        pending
            .try_reserve_exact(CHUNK)
            .map_err(|e| TerrainReadError::AllocationFailed(e.to_string()))?;
        Ok(Self {
            directory,
            segments,
            links,
            pending,
            chunks: Vec::new(),
            count: 0,
            max_segments,
            max_points,
            max_disk_bytes,
            control: control.clone(),
            _memory: memory,
        })
    }
    pub fn push(&mut self, segment: ContourSegment) -> Result<()> {
        self.control.check_cancelled()?;
        // Conservative active-file bound includes simultaneous merge input /
        // output, neighbours, boundary seeds, filesystem metadata and slack.
        if self.count >= self.max_segments
            || (self.count + 1)
                .saturating_mul(1024)
                .saturating_add(64 * 1024)
                > self.max_disk_bytes
        {
            return Err(fail(
                "contour spool limit exceeded; increase interval or reduce the AOI",
            ));
        }
        if segment.a.edge.level != segment.b.edge.level {
            return Err(fail("contour segment levels differ"));
        }
        self.segments
            .write_all(&segment.a.edge.level.to_le_bytes())
            .map_err(io)?;
        for point in [segment.a.point, segment.b.point] {
            for value in point {
                self.segments.write_all(&value.to_le_bytes()).map_err(io)?;
            }
        }
        for cell in [
            segment.a.edge.x.min(segment.b.edge.x),
            segment.a.edge.y.min(segment.b.edge.y),
        ] {
            self.segments.write_all(&cell.to_le_bytes()).map_err(io)?;
        }
        self.links.write_all(&[255; 16]).map_err(io)?;
        for (end, endpoint) in [segment.a, segment.b].into_iter().enumerate() {
            self.pending.push(Endpoint {
                edge: endpoint.edge,
                segment: self.count,
                end: end as u8,
                point: endpoint.point,
            });
            if self.pending.len() == CHUNK {
                self.flush_chunk()?;
            }
        }
        self.count += 1;
        Ok(())
    }
    fn flush_chunk(&mut self) -> Result<()> {
        if self.pending.is_empty() {
            return Ok(());
        }
        self.control.check_cancelled()?;
        self.pending.sort_unstable();
        let path = self
            .directory
            .path()
            .join(format!("chunk-{}", self.chunks.len()));
        let mut file = BufWriter::new(File::create(&path).map_err(io)?);
        for endpoint in &self.pending {
            endpoint.write(&mut file)?;
        }
        file.flush().map_err(io)?;
        self.pending.clear();
        self.chunks.push(path);
        Ok(())
    }
    fn merge(&self, inputs: &[PathBuf], output: &Path) -> Result<()> {
        let mut readers = inputs
            .iter()
            .map(|path| File::open(path).map(BufReader::new).map_err(io))
            .collect::<Result<Vec<_>>>()?;
        let mut heap = BinaryHeap::new();
        for (reader, input) in readers.iter_mut().enumerate() {
            if let Some(endpoint) = Endpoint::read(input)? {
                heap.push(Head { endpoint, reader });
            }
        }
        let mut out = BufWriter::new(File::create(output).map_err(io)?);
        let mut written = 0_u64;
        while let Some(head) = heap.pop() {
            if written.is_multiple_of(4096) {
                self.control.check_cancelled()?;
            }
            head.endpoint.write(&mut out)?;
            written += 1;
            if let Some(endpoint) = Endpoint::read(&mut readers[head.reader])? {
                heap.push(Head {
                    endpoint,
                    reader: head.reader,
                });
            }
        }
        out.flush().map_err(io)
    }
    pub fn finish(
        mut self,
        mut feature: impl FnMut(i64, Vec<[f64; 2]>, Vec<[i64; 2]>) -> Result<()>,
    ) -> Result<()> {
        self.flush_chunk()?;
        self.segments.flush().map_err(io)?;
        self.links.flush().map_err(io)?;
        self.control.check_cancelled()?;
        if self.count == 0 {
            return Ok(());
        }
        let mut pass = 0;
        while self.chunks.len() > 1 {
            let old = std::mem::take(&mut self.chunks);
            for (index, group) in old.chunks(FAN_IN).enumerate() {
                let output = self.directory.path().join(format!("merge-{pass}-{index}"));
                self.merge(group, &output)?;
                for path in group {
                    std::fs::remove_file(path).map_err(io)?;
                }
                self.chunks.push(output);
            }
            pass += 1;
        }
        let mut links = OpenOptions::new()
            .read(true)
            .write(true)
            .open(self.directory.path().join("links"))
            .map_err(io)?;
        let seeds_path = self.directory.path().join("seeds");
        let mut seeds = BufWriter::new(File::create(&seeds_path).map_err(io)?);
        let mut endpoints = BufReader::new(File::open(&self.chunks[0]).map_err(io)?);
        let mut pending = Endpoint::read(&mut endpoints)?;
        while let Some(first) = pending.take() {
            self.control.check_cancelled()?;
            pending = Endpoint::read(&mut endpoints)?;
            if pending.as_ref().is_some_and(|next| next.edge == first.edge) {
                let second = pending.take().expect("checked");
                if first.segment == second.segment || first.point != second.point {
                    return Err(fail("inconsistent shared contour edge"));
                }
                for (a, b) in [(&first, &second), (&second, &first)] {
                    links
                        .seek(SeekFrom::Start(a.segment * 16 + u64::from(a.end) * 8))
                        .map_err(io)?;
                    links
                        .write_all(&(b.segment * 2 + u64::from(b.end)).to_le_bytes())
                        .map_err(io)?;
                }
                pending = Endpoint::read(&mut endpoints)?;
                if pending.as_ref().is_some_and(|next| next.edge == first.edge) {
                    return Err(fail("contour edge has more than two owners"));
                }
            } else {
                seeds
                    .write_all(&(first.segment * 2 + u64::from(first.end)).to_le_bytes())
                    .map_err(io)?;
            }
        }
        seeds.flush().map_err(io)?;
        let visited_len = self.count.div_ceil(8) as usize;
        let _visited_memory = self.control.reserve_bytes(visited_len as u64)?;
        let mut visited = Vec::new();
        visited
            .try_reserve_exact(visited_len)
            .map_err(|e| TerrainReadError::AllocationFailed(e.to_string()))?;
        visited.resize(visited_len, 0_u8);
        let _feature_memory = self.control.reserve_bytes(self.max_points as u64 * 32)?;
        let mut segments = File::open(self.directory.path().join("segments")).map_err(io)?;
        let mut seeds = BufReader::new(File::open(seeds_path).map_err(io)?);
        let seen = |id: u64, visited: &[u8]| visited[id as usize / 8] & (1 << (id % 8)) != 0;
        let mut walk = |start: u64| -> Result<()> {
            if seen(start / 2, &visited) {
                return Ok(());
            }
            let mut points = Vec::new();
            points
                .try_reserve_exact(self.max_points)
                .map_err(|e| TerrainReadError::AllocationFailed(e.to_string()))?;
            let mut cells = Vec::new();
            cells
                .try_reserve_exact(self.max_points)
                .map_err(|e| TerrainReadError::AllocationFailed(e.to_string()))?;
            let mut next = start;
            let mut level = None;
            loop {
                self.control.check_cancelled()?;
                let id = next / 2;
                let entry = (next % 2) as usize;
                if id >= self.count || seen(id, &visited) {
                    return Err(fail("inconsistent contour walk"));
                }
                let mut record = [0_u8; 56];
                segments
                    .seek(SeekFrom::Start(id * SEGMENT_BYTES))
                    .map_err(io)?;
                segments.read_exact(&mut record).map_err(io)?;
                let number = |offset| {
                    u64::from_le_bytes(record[offset..offset + 8].try_into().expect("fixed record"))
                };
                let height = number(0) as i64;
                if level.is_some_and(|old| old != height) {
                    return Err(fail("stitched contour changes elevation"));
                }
                level = Some(height);
                let p = [
                    [f64::from_bits(number(8)), f64::from_bits(number(16))],
                    [f64::from_bits(number(24)), f64::from_bits(number(32))],
                ];
                if points.is_empty() {
                    points.push(p[entry]);
                }
                if points.len() >= self.max_points {
                    return Err(fail(
                        "contour feature point limit exceeded; increase interval or reduce AOI",
                    ));
                }
                points.push(p[1 - entry]);
                cells.push([number(40) as i64, number(48) as i64]);
                visited[id as usize / 8] |= 1 << (id % 8);
                let mut bytes = [0_u8; 8];
                links
                    .seek(SeekFrom::Start(id * 16 + (1 - entry) as u64 * 8))
                    .map_err(io)?;
                links.read_exact(&mut bytes).map_err(io)?;
                next = u64::from_le_bytes(bytes);
                if next == NONE || next == start {
                    break;
                }
            }
            normalize_retraced_chain(&mut points, &self.control)?;
            if canonicalize_line(&mut points) {
                cells.sort_unstable();
                cells.dedup();
                feature(level.expect("at least one segment"), points, cells)?;
            }
            Ok(())
        };
        loop {
            let mut bytes = [0_u8; 8];
            if seeds.read(&mut bytes[..1]).map_err(io)? == 0 {
                break;
            }
            seeds.read_exact(&mut bytes[1..]).map_err(io)?;
            walk(u64::from_le_bytes(bytes))?;
        }
        for id in 0..self.count {
            walk(id * 2)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use carto_core::{Crs, terrain::ProcessingGrid};
    use carto_terrain::contours::march_cell;

    fn lines(size: usize, values: &[f64], missing: Option<usize>, reverse: bool) -> Vec<Vec<u64>> {
        lines_at_resolution(size, values, missing, reverse, 10.)
    }
    pub(super) fn lines_at_resolution(
        size: usize,
        values: &[f64],
        missing: Option<usize>,
        reverse: bool,
        resolution_m: f64,
    ) -> Vec<Vec<u64>> {
        let grid = ProcessingGrid {
            crs: Crs::Epsg { code: 2056 },
            origin: [2_600_000., 1_200_000.],
            resolution_m,
            width: size as u64,
            height: size as u64,
        };
        let control = TerrainReadControl::new(16 * 1024 * 1024).unwrap();
        let mut spool = ContourSpool::new(&control, 10_000, 10_000, 32 * 1024 * 1024).unwrap();
        let mut cells: Vec<_> = (0..size - 1)
            .flat_map(|y| (0..size - 1).map(move |x| (x, y)))
            .collect();
        if reverse {
            cells.reverse();
        }
        for (x, y) in cells {
            let indices = [
                y * size + x,
                y * size + x + 1,
                (y + 1) * size + x + 1,
                (y + 1) * size + x,
            ];
            if missing.is_some_and(|m| indices.contains(&m)) {
                continue;
            }
            for segment in march_cell(&grid, x as i64, y as i64, 0, 0., indices.map(|i| values[i]))
                .unwrap()
                .into_iter()
                .flatten()
            {
                spool
                    .push(if reverse {
                        ContourSegment {
                            a: segment.b,
                            b: segment.a,
                        }
                    } else {
                        segment
                    })
                    .unwrap();
            }
        }
        let mut output = Vec::new();
        spool
            .finish(|level, points, _cells| {
                assert_eq!(level, 0);
                output.push(points.into_iter().flatten().map(f64::to_bits).collect());
                Ok(())
            })
            .unwrap();
        output.sort();
        assert_eq!(control.used_bytes(), 0);
        output
    }
    #[test]
    fn contour_spool_exact_vertices_saddles_rings_and_nodata_ignore_cell_order() {
        let size = 9;
        let ramp: Vec<_> = (0..size)
            .flat_map(|y| (0..size).map(move |x| x as f64 - y as f64))
            .collect();
        let line = lines(size, &ramp, None, false);
        assert_eq!(line, lines(size, &ramp, None, true));
        assert_eq!(line.len(), 1);
        // Exact-level diagonal vertices are shared by four independently owned
        // cells; zero-length bridges join them without a seam or extra feature.
        assert_eq!(line[0].len(), size * 2);
        let hole = lines(size, &ramp, Some(4 * size + 4), false);
        assert_eq!(hole, lines(size, &ramp, Some(4 * size + 4), true));
        assert_eq!(hole.len(), 2);
        let ring: Vec<_> = (0..size)
            .flat_map(|y| {
                (0..size).map(move |x| 9. - (x as f64 - 4.).powi(2) - (y as f64 - 4.).powi(2))
            })
            .collect();
        let ring_lines = lines(size, &ring, None, false);
        assert_eq!(ring_lines, lines(size, &ring, None, true));
        assert_eq!(ring_lines.len(), 1);
        assert_eq!(
            &ring_lines[0][..2],
            &ring_lines[0][ring_lines[0].len() - 2..]
        );
        let checker: Vec<_> = (0..size)
            .flat_map(|y| (0..size).map(move |x| if (x + y) % 2 == 0 { 1. } else { -1. }))
            .collect();
        assert_eq!(
            lines(size, &checker, None, false),
            lines(size, &checker, None, true)
        );
    }
    #[test]
    fn contour_spool_limits_and_cancel_release_every_reservation() {
        let control = TerrainReadControl::new(16 * 1024 * 1024).unwrap();
        let spool = ContourSpool::new(&control, 100, 100, 1024 * 1024).unwrap();
        control
            .cancellation_token()
            .store(true, std::sync::atomic::Ordering::Release);
        assert!(matches!(
            spool.finish(|_, _, _| Ok(())),
            Err(TerrainReadError::Cancelled)
        ));
        assert_eq!(control.used_bytes(), 0);
    }
}

#[cfg(test)]
mod exact_vertex_regression {
    #[test]
    fn isolated_exact_level_extrema_at_decimal_resolution_emit_no_microscopic_ring() {
        for maximum in [true, false] {
            let mut values = vec![if maximum { -1. } else { 1. }; 81];
            values[4 * 9 + 5] = 0.;
            for reverse in [false, true] {
                assert!(
                    super::tests::lines_at_resolution(9, &values, None, reverse, 0.1).is_empty()
                );
            }
        }
    }
}
