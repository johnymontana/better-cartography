//! Disk-backed four-connected polygon topology on exact integer cell corners.
//! Component identity resolves diagonal contacts before directed cycle tracing;
//! neither approximate coordinates nor provider tile boundaries enter this code.
mod pages;
use std::fs::File;
use std::io::{BufReader, BufWriter, Read, Seek, SeekFrom, Write};

use carto_terrain::{TerrainMemoryReservation, TerrainReadControl, TerrainReadError};
use pages::PagedFile;

type Result<T> = std::result::Result<T, TerrainReadError>;
const MISSING: u16 = u16::MAX;
const UNWRITTEN: u16 = u16::MAX - 1;
const NONE: u64 = u64::MAX;
const NODE_BYTES: u64 = 64;
fn fail(message: impl Into<String>) -> TerrainReadError {
    TerrainReadError::InvalidConfiguration(message.into())
}
fn io(error: std::io::Error) -> TerrainReadError {
    TerrainReadError::Io(error.to_string())
}
fn allocation(error: std::collections::TryReserveError) -> TerrainReadError {
    TerrainReadError::AllocationFailed(error.to_string())
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct SpoolLimits {
    pub max_cells: u64,
    pub max_edges: u64,
    pub max_points: usize,
    pub max_rings: usize,
    pub max_disk_bytes: u64,
}
impl Default for SpoolLimits {
    fn default() -> Self {
        Self {
            max_cells: 64_000_000,
            max_edges: 8_000_000,
            max_points: 1_000_000,
            max_rings: 100_000,
            max_disk_bytes: 4 * 1024 * 1024 * 1024,
        }
    }
}
#[derive(Clone, Copy)]
struct Node {
    parent: u64,
    minimum: u64,
    count: u64,
    rank: u64,
    first_ring: u64,
    rings: u64,
    points: u64,
}
impl Node {
    fn new(id: u64) -> Self {
        Self {
            parent: id,
            minimum: id,
            count: 1,
            rank: 0,
            first_ring: NONE,
            rings: 0,
            points: 0,
        }
    }
    fn bytes(self) -> [u8; 64] {
        let mut bytes = [0; 64];
        for (i, v) in [
            self.parent,
            self.minimum,
            self.count,
            self.rank,
            self.first_ring,
            self.rings,
            self.points,
        ]
        .into_iter()
        .enumerate()
        {
            bytes[i * 8..i * 8 + 8].copy_from_slice(&v.to_le_bytes());
        }
        bytes
    }
    fn read(bytes: [u8; 64]) -> Self {
        let v = |i: usize| {
            u64::from_le_bytes(bytes[i * 8..i * 8 + 8].try_into().expect("fixed record"))
        };
        Self {
            parent: v(0),
            minimum: v(1),
            count: v(2),
            rank: v(3),
            first_ring: v(4),
            rings: v(5),
            points: v(6),
        }
    }
}

/// Rings omit their repeated closing point, and use AOI-relative pixel corners.
/// Exterior is first, world-CCW (row-y clockwise); holes are sorted world-CW.
/// The callback borrows this object while the spool retains its memory lease.
pub(crate) struct ClassPolygon {
    pub class: u16,
    pub cell_count: u64,
    pub rings: Vec<Vec<[i64; 2]>>,
}

pub(crate) struct ClassSpool {
    width: u32,
    height: u32,
    count: u64,
    classes: PagedFile,
    nodes: PagedFile,
    visited: PagedFile,
    ring_file: BufWriter<File>,
    ring_bytes: u64,
    base_bytes: u64,
    edges: u64,
    limits: SpoolLimits,
    control: TerrainReadControl,
    directory: tempfile::TempDir,
    _buffers: TerrainMemoryReservation,
}
impl ClassSpool {
    pub fn new(
        width: u32,
        height: u32,
        limits: SpoolLimits,
        control: &TerrainReadControl,
    ) -> Result<Self> {
        control.check_cancelled()?;
        let count = u64::from(width) * u64::from(height);
        if count == 0
            || count > limits.max_cells
            || limits.max_cells > 256_000_000
            || limits.max_edges == 0
            || limits.max_edges > 64_000_000
            || !(4..=1_000_000).contains(&limits.max_points)
            || !(1..=100_000).contains(&limits.max_rings)
        {
            return Err(fail("invalid class topology limits or AOI cell count"));
        }
        let node_bytes = count
            .checked_mul(NODE_BYTES)
            .ok_or_else(|| fail("component file size overflow"))?;
        let class_bytes = count * 2;
        let visited_bytes = count.div_ceil(2);
        let base_bytes = node_bytes
            .checked_add(class_bytes)
            .and_then(|n| n.checked_add(visited_bytes))
            .and_then(|n| n.checked_add(4 * 1024 * 1024))
            .ok_or_else(|| fail("class spool size overflow"))?;
        if base_bytes > limits.max_disk_bytes {
            return Err(fail(
                "class spool quota is too small for this AOI; reduce its dimensions",
            ));
        }
        let buffers = control.reserve_bytes(65_536)?;
        let directory = tempfile::Builder::new()
            .prefix("carto-class-spool-")
            .tempdir()
            .map_err(io)?;
        let mut classes = PagedFile::new(&directory.path().join("classes"), class_bytes, control)?;
        classes.initialize_u16(UNWRITTEN)?;
        let nodes = PagedFile::new(&directory.path().join("components"), node_bytes, control)?;
        let visited = PagedFile::new(&directory.path().join("visited"), visited_bytes, control)?;
        let ring_file = BufWriter::new(File::create(directory.path().join("rings")).map_err(io)?);
        Ok(Self {
            width,
            height,
            count,
            classes,
            nodes,
            visited,
            ring_file,
            ring_bytes: 0,
            base_bytes,
            edges: 0,
            limits,
            control: control.clone(),
            directory,
            _buffers: buffers,
        })
    }
    fn index(&self, x: i64, y: i64) -> Option<u64> {
        (x >= 0 && y >= 0 && x < i64::from(self.width) && y < i64::from(self.height))
            .then(|| y as u64 * u64::from(self.width) + x as u64)
    }
    fn class(&mut self, id: u64) -> Result<u16> {
        if id >= self.count {
            return Err(fail("class address exceeds raster"));
        }
        Ok(u16::from_le_bytes(self.classes.read::<2>(id * 2)?))
    }
    pub fn set(&mut self, x: u32, y: u32, class: Option<u16>) -> Result<()> {
        let id = self
            .index(i64::from(x), i64::from(y))
            .ok_or_else(|| fail("class write outside AOI"))?;
        if class.is_some_and(|v| v >= UNWRITTEN) {
            return Err(fail("class code collides with spool sentinel"));
        }
        if self.class(id)? != UNWRITTEN {
            return Err(fail("class cell was assigned twice"));
        }
        self.classes
            .write(id * 2, &class.unwrap_or(MISSING).to_le_bytes())
    }
    fn node(&mut self, id: u64) -> Result<Node> {
        if id >= self.count {
            return Err(fail("component address exceeds raster"));
        }
        Ok(Node::read(self.nodes.read::<64>(id * NODE_BYTES)?))
    }
    fn put_node(&mut self, id: u64, node: Node) -> Result<()> {
        if id >= self.count {
            return Err(fail("component address exceeds raster"));
        }
        self.nodes.write(id * NODE_BYTES, &node.bytes())
    }
    fn root(&mut self, mut id: u64) -> Result<u64> {
        // Rank cannot exceed log2(admitted cell count). Path halving needs no
        // retained traversal vector and keeps cache eviction semantically inert.
        for _ in 0..64 {
            let mut node = self.node(id)?;
            if node.parent == id {
                return Ok(id);
            }
            if node.parent >= self.count {
                return Err(fail("invalid component parent"));
            }
            let parent = self.node(node.parent)?;
            node.parent = parent.parent;
            self.put_node(id, node)?;
            id = node.parent;
        }
        Err(fail("component parent chain exceeded its rank bound"))
    }
    fn union(&mut self, a: u64, b: u64) -> Result<()> {
        let (mut a, mut b) = (self.root(a)?, self.root(b)?);
        if a == b {
            return Ok(());
        }
        let (mut x, mut y) = (self.node(a)?, self.node(b)?);
        if x.rank < y.rank || (x.rank == y.rank && x.minimum > y.minimum) {
            std::mem::swap(&mut a, &mut b);
            std::mem::swap(&mut x, &mut y);
        }
        y.parent = a;
        x.minimum = x.minimum.min(y.minimum);
        x.count = x
            .count
            .checked_add(y.count)
            .ok_or_else(|| fail("class count overflow"))?;
        if x.rank == y.rank {
            x.rank += 1;
        }
        self.put_node(a, x)?;
        self.put_node(b, y)
    }
    fn components(&mut self) -> Result<()> {
        for id in 0..self.count {
            let class = self.class(id)?;
            if class == UNWRITTEN {
                return Err(fail("class raster has an unassigned cell"));
            }
            if class == MISSING {
                continue;
            }
            self.put_node(id, Node::new(id))?;
            if !id.is_multiple_of(u64::from(self.width)) && self.class(id - 1)? == class {
                self.union(id, id - 1)?;
            }
            if id >= u64::from(self.width) && self.class(id - u64::from(self.width))? == class {
                self.union(id, id - u64::from(self.width))?;
            }
        }
        for id in 0..self.count {
            if self.class(id)? == MISSING {
                continue;
            }
            let root = self.root(id)?;
            let mut node = self.node(id)?;
            node.parent = root;
            self.put_node(id, node)?;
        }
        Ok(())
    }
    fn geometry(&self, edge: u64) -> ([i64; 2], [i64; 2], u8) {
        let id = edge / 4;
        let x = (id % u64::from(self.width)) as i64;
        let y = (id / u64::from(self.width)) as i64;
        // Directions N,E,S,W are clockwise in world coordinates. Owned cells
        // remain LEFT: top west, right north, bottom east, left south.
        match edge % 4 {
            0 => ([x + 1, y], [x, y], 3),
            1 => ([x + 1, y + 1], [x + 1, y], 0),
            2 => ([x, y + 1], [x + 1, y + 1], 1),
            _ => ([x, y], [x, y + 1], 2),
        }
    }
    fn boundary(&mut self, edge: u64) -> Result<bool> {
        let id = edge / 4;
        let class = self.class(id)?;
        if class == MISSING {
            return Ok(false);
        }
        let x = (id % u64::from(self.width)) as i64;
        let y = (id / u64::from(self.width)) as i64;
        let (x, y) = match edge % 4 {
            0 => (x, y - 1),
            1 => (x + 1, y),
            2 => (x, y + 1),
            _ => (x - 1, y),
        };
        match self.index(x, y) {
            Some(other) => Ok(self.class(other)? != class),
            None => Ok(true),
        }
    }
    fn seen(&mut self, edge: u64) -> Result<bool> {
        Ok(self.visited.read::<1>(edge / 8)?[0] & (1 << (edge % 8)) != 0)
    }
    fn mark(&mut self, edge: u64) -> Result<()> {
        let value = self.visited.read::<1>(edge / 8)?[0] | (1 << (edge % 8));
        self.visited.write(edge / 8, &[value])
    }
    fn candidates(
        &mut self,
        vertex: [i64; 2],
        root: u64,
        outgoing: bool,
    ) -> Result<([u64; 2], usize)> {
        let [x, y] = vertex;
        let cells = if outgoing {
            [(x - 1, y, 0), (x - 1, y - 1, 1), (x, y - 1, 2), (x, y, 3)]
        } else {
            [(x, y, 0), (x - 1, y, 1), (x - 1, y - 1, 2), (x, y - 1, 3)]
        };
        let mut edges = [NONE; 2];
        let mut count = 0;
        for (x, y, side) in cells {
            if let Some(id) = self.index(x, y) {
                if self.class(id)? == MISSING || self.node(id)?.parent != root {
                    continue;
                }
                let edge = id * 4 + side;
                if self.boundary(edge)? {
                    if count == 2 {
                        return Err(fail("class boundary vertex exceeds two owned edges"));
                    }
                    edges[count] = edge;
                    count += 1;
                }
            }
        }
        Ok((edges, count))
    }
    fn successor(&mut self, edge: u64, root: u64) -> Result<u64> {
        let (_, end, direction) = self.geometry(edge);
        let (outgoing, count) = self.candidates(end, root, true)?;
        let (_, incoming) = self.candidates(end, root, false)?;
        if count == 0 || count != incoming {
            return Err(fail("unbalanced class boundary degree"));
        }
        if count == 1 {
            return Ok(outgoing[0]);
        }
        let right = (direction + 1) % 4;
        let left = (direction + 3) % 4;
        let directions = [self.geometry(outgoing[0]).2, self.geometry(outgoing[1]).2];
        if !directions.contains(&right) || !directions.contains(&left) {
            return Err(fail("ambiguous class junction is not a diagonal contact"));
        }
        // Same-component diagonal contact: follow each excluded quadrant, making
        // separate simple shell/hole cycles rather than a pinched figure-eight.
        Ok(outgoing[usize::from(directions[0] != right)])
    }
    fn trace(&mut self, start: u64) -> Result<()> {
        let root = self.node(start / 4)?.parent;
        let mut component = self.node(root)?;
        let remaining = self
            .limits
            .max_points
            .checked_sub(component.points as usize)
            .ok_or_else(|| fail("class feature point limit exceeded"))?
            // A component cannot have more turns than its four sides per cell.
            // Tiny islands should not reserve the million-point global cap.
            .min(
                usize::try_from(component.count * 4)
                    .map_err(|_| fail("class component edge count exceeds platform capacity"))?,
            );
        if remaining < 4 {
            return Err(fail("class feature point limit exceeded; reduce AOI"));
        }
        let _memory = self.control.reserve_bytes(remaining as u64 * 16 + 4096)?;
        let mut points = Vec::new();
        points.try_reserve_exact(remaining).map_err(allocation)?;
        if points.capacity() > remaining {
            return Err(fail("ring allocation exceeds admitted capacity"));
        }
        let mut edge = start;
        points.push(self.geometry(start).0);
        loop {
            if self.seen(edge)? {
                return Err(fail("class boundary revisited before closing"));
            }
            self.edges += 1;
            if self.edges > self.limits.max_edges {
                return Err(fail("class boundary edge quota exceeded; reduce AOI"));
            }
            self.mark(edge)?;
            let (_, end, direction) = self.geometry(edge);
            let next = self.successor(edge, root)?;
            if next == start {
                break;
            }
            if self.geometry(next).2 != direction {
                if points.len() == remaining {
                    return Err(fail("class feature point limit exceeded; reduce AOI"));
                }
                points.push(end);
            }
            edge = next;
        }
        // The row-order starting edge may lie in the middle of a straight side.
        if points.len() >= 3 && collinear(points[points.len() - 1], points[0], points[1]) {
            points.remove(0);
        }
        if points.len() < 4 {
            return Err(fail("degenerate class ring"));
        }
        let first = points
            .iter()
            .enumerate()
            .min_by_key(|(_, p)| **p)
            .map(|(i, _)| i)
            .expect("nonempty ring");
        points.rotate_left(first);
        let area = area2(&points)?;
        if area == 0 {
            return Err(fail("zero-area class ring"));
        }
        component.points += points.len() as u64;
        component.rings += 1;
        if component.rings > self.limits.max_rings as u64 {
            return Err(fail("class feature ring quota exceeded; reduce AOI"));
        }
        let record_bytes = 32_u64
            .checked_add(points.len() as u64 * 16)
            .ok_or_else(|| fail("ring file overflow"))?;
        let after = self
            .ring_bytes
            .checked_add(record_bytes)
            .ok_or_else(|| fail("ring file overflow"))?;
        if self
            .base_bytes
            .checked_add(after)
            .is_none_or(|n| n > self.limits.max_disk_bytes)
        {
            return Err(fail("class ring spool quota exceeded; reduce AOI"));
        }
        self.ring_file
            .write_all(&component.first_ring.to_le_bytes())
            .map_err(io)?;
        self.ring_file
            .write_all(&(points.len() as u64).to_le_bytes())
            .map_err(io)?;
        self.ring_file.write_all(&area.to_le_bytes()).map_err(io)?;
        for (i, p) in points.into_iter().enumerate() {
            if i.is_multiple_of(4096) {
                self.control.check_cancelled()?;
            }
            for v in p {
                self.ring_file.write_all(&v.to_le_bytes()).map_err(io)?;
            }
        }
        component.first_ring = self.ring_bytes;
        self.ring_bytes = after;
        self.put_node(root, component)
    }
    pub fn finish(mut self, mut emit: impl FnMut(&ClassPolygon) -> Result<()>) -> Result<()> {
        self.components()?;
        for id in 0..self.count {
            if self.class(id)? == MISSING {
                continue;
            }
            for side in 0..4 {
                let edge = id * 4 + side;
                if self.boundary(edge)? && !self.seen(edge)? {
                    self.trace(edge)?;
                }
            }
        }
        self.control.check_cancelled()?;
        self.ring_file.flush().map_err(io)?;
        let mut reader =
            BufReader::new(File::open(self.directory.path().join("rings")).map_err(io)?);
        for id in 0..self.count {
            self.control.check_cancelled()?;
            let class = self.class(id)?;
            if class == MISSING {
                continue;
            }
            let node = self.node(id)?;
            if node.parent != id {
                continue;
            }
            if node.rings == 0
                || node.rings > self.limits.max_rings as u64
                || node.points > self.limits.max_points as u64
            {
                return Err(fail("invalid class component ring inventory"));
            }
            // Coordinates, ring vectors, caller WKB/native geometry scratch and
            // temporary hole ordering all remain covered during the callback.
            let _memory = self
                .control
                .reserve_bytes(node.points * 96 + node.rings * 128 + 65_536)?;
            let mut rings = Vec::new();
            rings
                .try_reserve_exact(node.rings as usize)
                .map_err(allocation)?;
            let mut offset = node.first_ring;
            let mut points = 0_u64;
            let mut total_area = 0_i128;
            let mut exterior = None;
            for ring in 0..node.rings {
                if offset == NONE || offset.checked_add(32).is_none_or(|n| n > self.ring_bytes) {
                    return Err(fail("ring offset exceeds spool"));
                }
                reader.seek(SeekFrom::Start(offset)).map_err(io)?;
                let mut header = [0; 32];
                reader.read_exact(&mut header).map_err(io)?;
                let next = u64::from_le_bytes(header[..8].try_into().expect("fixed record"));
                let count = u64::from_le_bytes(header[8..16].try_into().expect("fixed record"));
                let area = i128::from_le_bytes(header[16..].try_into().expect("fixed record"));
                points = points
                    .checked_add(count)
                    .ok_or_else(|| fail("ring point inventory overflow"))?;
                if count < 4
                    || points > node.points
                    || count
                        .checked_mul(16)
                        .and_then(|n| n.checked_add(32))
                        .and_then(|n| offset.checked_add(n))
                        .is_none_or(|n| n > self.ring_bytes)
                {
                    return Err(fail("ring size exceeds inventory"));
                }
                let mut coordinates = Vec::new();
                coordinates
                    .try_reserve_exact(count as usize)
                    .map_err(allocation)?;
                for i in 0..count {
                    if i.is_multiple_of(4096) {
                        self.control.check_cancelled()?;
                    }
                    let mut bytes = [0; 16];
                    reader.read_exact(&mut bytes).map_err(io)?;
                    coordinates.push([
                        i64::from_le_bytes(bytes[..8].try_into().expect("fixed record")),
                        i64::from_le_bytes(bytes[8..].try_into().expect("fixed record")),
                    ]);
                }
                if area != area2(&coordinates)? {
                    return Err(fail("class ring area differs from spool"));
                }
                total_area = total_area
                    .checked_add(area)
                    .ok_or_else(|| fail("class area overflow"))?;
                if area > 0 && exterior.replace(ring as usize).is_some() {
                    return Err(fail(
                        "four-connected class component has multiple exteriors",
                    ));
                }
                rings.push(coordinates);
                offset = next;
            }
            if points != node.points || offset != NONE || total_area != i128::from(node.count) * 2 {
                return Err(fail("class rings do not exactly cover their cells"));
            }
            let exterior = exterior.ok_or_else(|| fail("class component has no exterior"))?;
            rings.swap(0, exterior);
            rings[1..].sort_unstable();
            emit(&ClassPolygon {
                class,
                cell_count: node.count,
                rings,
            })?;
        }
        self.control.check_cancelled()?;
        Ok(())
    }
}
fn collinear(a: [i64; 2], b: [i64; 2], c: [i64; 2]) -> bool {
    (a[0] == b[0] && b[0] == c[0]) || (a[1] == b[1] && b[1] == c[1])
}
/// Positive exterior area in world XY (the row-y integer lattice reverses sign).
fn area2(points: &[[i64; 2]]) -> Result<i128> {
    let [ox, oy] = points[0];
    let mut area = 0_i128;
    for i in 0..points.len() {
        let a = points[i];
        let b = points[(i + 1) % points.len()];
        let term = i128::from(a[1] - oy) * i128::from(b[0] - ox)
            - i128::from(a[0] - ox) * i128::from(b[1] - oy);
        area = area
            .checked_add(term)
            .ok_or_else(|| fail("integer class area overflow"))?;
    }
    Ok(area)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    type Captured = (u16, u64, Vec<Vec<[i64; 2]>>);
    fn limits() -> SpoolLimits {
        SpoolLimits {
            max_cells: 10_000,
            max_edges: 40_000,
            max_points: 10_000,
            max_rings: 1_000,
            max_disk_bytes: 16 * 1024 * 1024,
        }
    }
    pub(super) fn collect(fixture: &str, reverse: bool) -> Vec<Captured> {
        let rows: Vec<_> = fixture.split_whitespace().map(str::as_bytes).collect();
        let (width, height) = (rows[0].len() as u32, rows.len() as u32);
        let control = TerrainReadControl::new(8 * 1024 * 1024).unwrap();
        let mut spool = ClassSpool::new(width, height, limits(), &control).unwrap();
        let mut addresses: Vec<_> = (0..height)
            .flat_map(|y| (0..width).map(move |x| (x, y)))
            .collect();
        if reverse {
            addresses.reverse();
        }
        for (x, y) in addresses {
            let value = rows[y as usize][x as usize];
            spool
                .set(
                    x,
                    y,
                    (value != b'.').then_some(u16::from(value.saturating_sub(b'A'))),
                )
                .unwrap();
        }
        let mut polygons = Vec::new();
        spool
            .finish(|p| {
                polygons.push((p.class, p.cell_count, p.rings.clone()));
                Ok(())
            })
            .unwrap();
        assert_eq!(control.used_bytes(), 0);
        polygons.sort();
        polygons
    }
    fn contains(ring: &[[i64; 2]], x: usize, y: usize) -> bool {
        // Cell centres in doubled integer coordinates never lie on grid edges.
        let (px, py) = (x as i64 * 2 + 1, y as i64 * 2 + 1);
        let mut inside = false;
        for i in 0..ring.len() {
            let a = ring[i];
            let b = ring[(i + 1) % ring.len()];
            if a[0] == b[0] && ((2 * a[1] > py) != (2 * b[1] > py)) && px < 2 * a[0] {
                inside = !inside;
            }
        }
        inside
    }
    pub(super) fn assert_coverage(fixture: &str, polygons: &[Captured]) {
        let rows: Vec<_> = fixture.split_whitespace().map(str::as_bytes).collect();
        let mut edges = BTreeMap::new();
        for (class, count, rings) in polygons {
            assert!(area2(&rings[0]).unwrap() > 0);
            assert!(rings[1..].iter().all(|r| area2(r).unwrap() < 0));
            assert_eq!(
                rings.iter().map(|r| area2(r).unwrap()).sum::<i128>(),
                i128::from(*count) * 2
            );
            for ring in rings {
                for i in 0..ring.len() {
                    let mut a = ring[i];
                    let b = ring[(i + 1) % ring.len()];
                    let delta = [(b[0] - a[0]).signum(), (b[1] - a[1]).signum()];
                    assert!(delta[0] == 0 || delta[1] == 0);
                    while a != b {
                        let next = [a[0] + delta[0], a[1] + delta[1]];
                        assert_eq!(
                            edges.insert((*class, a, next), 1),
                            None,
                            "duplicate directed class edge"
                        );
                        a = next;
                    }
                }
            }
        }
        for (y, row) in rows.iter().enumerate() {
            for (x, value) in row.iter().enumerate() {
                let owners: Vec<_> = polygons
                    .iter()
                    .filter(|(_, _, rings)| {
                        contains(&rings[0], x, y) && !rings[1..].iter().any(|r| contains(r, x, y))
                    })
                    .map(|p| p.0)
                    .collect();
                if *value == b'.' {
                    assert!(owners.is_empty());
                } else {
                    assert_eq!(owners, vec![u16::from(*value - b'A')]);
                }
            }
        }
    }
    #[test]
    fn literal_cells_dissolve_preserve_holes_and_never_join_diagonal_components() {
        for (fixture, counts) in [
            ("A", vec![1]),
            ("AA AA", vec![4]),
            ("A. .A", vec![1, 1]),
            ("AB BA", vec![1, 1, 1, 1]),
            ("AA AB", vec![1, 3]),
            ("AAA A.A AAA", vec![8]),
            ("AAA A.A AA.", vec![7]),
            ("AAAAA A.AAA AA.AA AAAAA AAAAA", vec![23]),
            ("AAAAA A...A A.A.A A...A AAAAA", vec![1, 16]),
            ("AA.AA .AAA. AA.AA", vec![11]),
            ("ABC BCD CDA", vec![1, 1, 1, 1, 1, 1, 1, 1, 1]),
            ("... ...", vec![]),
        ] {
            let polygons = collect(fixture, false);
            let mut actual: Vec<_> = polygons.iter().map(|p| p.1).collect();
            actual.sort();
            assert_eq!(actual, counts, "{fixture}");
            assert_coverage(fixture, &polygons);
            assert_eq!(
                polygons,
                collect(fixture, true),
                "reverse writes: {fixture}"
            );
        }
        let pinch = collect("AAA A.A AA.", false);
        assert_eq!(pinch[0].2.len(), 2);
        assert_eq!(area2(&pinch[0].2[0]).unwrap(), 16);
        assert_eq!(area2(&pinch[0].2[1]).unwrap(), -2);
        assert_eq!(collect("AA AA", false)[0].2[0].len(), 4);
    }
    #[test]
    fn incomplete_duplicate_and_quota_cases_fail_without_retaining_memory() {
        let control = TerrainReadControl::new(8 * 1024 * 1024).unwrap();
        let mut spool = ClassSpool::new(2, 2, limits(), &control).unwrap();
        spool.set(0, 0, Some(0)).unwrap();
        assert!(spool.set(0, 0, None).is_err());
        assert!(spool.finish(|_| Ok(())).is_err());
        assert_eq!(control.used_bytes(), 0);
        for restricted in [
            SpoolLimits {
                max_edges: 3,
                ..limits()
            },
            SpoolLimits {
                max_points: 4,
                ..limits()
            },
            SpoolLimits {
                max_rings: 1,
                ..limits()
            },
        ] {
            let mut spool = ClassSpool::new(3, 3, restricted, &control).unwrap();
            for y in 0..3 {
                for x in 0..3 {
                    spool
                        .set(x, y, if x == 1 && y == 1 { None } else { Some(0) })
                        .unwrap();
                }
            }
            assert!(spool.finish(|_| Ok(())).is_err());
            assert_eq!(control.used_bytes(), 0);
        }
        assert!(
            ClassSpool::new(
                100,
                100,
                SpoolLimits {
                    max_disk_bytes: 1,
                    ..limits()
                },
                &control
            )
            .is_err()
        );
        control.cancel();
        assert!(matches!(
            ClassSpool::new(1, 1, limits(), &control),
            Err(TerrainReadError::Cancelled)
        ));
        assert_eq!(control.used_bytes(), 0);
    }
}

#[cfg(test)]
mod native_topology_tests {
    use super::tests::{assert_coverage, collect};
    use crate::Database;

    fn wkb(rings: &[Vec<[i64; 2]>]) -> Vec<u8> {
        let mut bytes = vec![1];
        bytes.extend(3u32.to_le_bytes());
        bytes.extend((rings.len() as u32).to_le_bytes());
        for ring in rings {
            bytes.extend((ring.len() as u32 + 1).to_le_bytes());
            for point in ring.iter().chain(std::iter::once(&ring[0])) {
                for v in point {
                    bytes.extend((*v as f64).to_le_bytes());
                }
            }
        }
        bytes
    }
    #[test]
    fn native_validity_and_literal_unit_square_union_match_at_critical_contacts() {
        let db = Database::open_in_memory().unwrap();
        db.conn().execute_batch("CREATE TEMP TABLE actual (class INTEGER, geom GEOMETRY); CREATE TEMP TABLE expected (class INTEGER, geom GEOMETRY);").unwrap();
        for fixture in [
            "A",
            "AA AA",
            "A. .A",
            "AB BA",
            "AA AB",
            "AAA A.A AAA",
            "AAA A.A AA.",
            "AAAAA A.AAA AA.AA AAAAA AAAAA",
            "AAAAA A...A A.A.A A...A AAAAA",
            "AA.AA .AAA. AA.AA",
            "ABC BCD CDA",
        ] {
            db.conn()
                .execute_batch("DELETE FROM actual; DELETE FROM expected;")
                .unwrap();
            for (class, _, rings) in collect(fixture, false) {
                let bytes = wkb(&rings);
                let valid: bool = db
                    .conn()
                    .query_row("SELECT ST_IsValid(ST_GeomFromWKB(?))", [&bytes], |row| {
                        row.get(0)
                    })
                    .unwrap();
                assert!(valid, "native ring validity: {fixture}, class{class}");
                db.conn()
                    .execute(
                        "INSERT INTO actual VALUES (?,ST_GeomFromWKB(?))",
                        duckdb::params![class, bytes],
                    )
                    .unwrap();
            }
            for (y, row) in fixture.split_whitespace().enumerate() {
                for (x, value) in row.bytes().enumerate() {
                    if value != b'.' {
                        db.conn()
                            .execute(
                                "INSERT INTO expected VALUES (?,ST_MakeEnvelope(?,?,?,?))",
                                duckdb::params![
                                    u16::from(value - b'A'),
                                    x as f64,
                                    y as f64,
                                    (x + 1) as f64,
                                    (y + 1) as f64
                                ],
                            )
                            .unwrap();
                    }
                }
            }
            let differences: f64 = db.conn().query_row("WITH a AS (SELECT class,ST_Union_Agg(geom) geom FROM actual GROUP BY class), e AS (SELECT class,ST_Union_Agg(geom) geom FROM expected GROUP BY class) SELECT sum(ST_Area(ST_Difference(a.geom,e.geom))+ST_Area(ST_Difference(e.geom,a.geom))) FROM a JOIN e USING(class)",[],|row| row.get(0)).unwrap();
            assert_eq!(differences, 0., "literal coverage: {fixture}");
            let overlaps: f64 = db.conn().query_row("SELECT coalesce(sum(ST_Area(ST_Intersection(a.geom,b.geom))),0) FROM actual a JOIN actual b ON a.rowid<b.rowid",[],|row| row.get(0)).unwrap();
            assert_eq!(overlaps, 0., "no inter-feature area overlap: {fixture}");
        }
    }
    #[test]
    fn all_three_by_three_binary_neighborhoods_have_valid_exact_coverage() {
        let db = Database::open_in_memory().unwrap();
        let mut validate = db
            .conn()
            .prepare("SELECT ST_IsValid(ST_GeomFromWKB(?))")
            .unwrap();
        for bits in 0_u16..512 {
            let mut fixture = String::new();
            for i in 0..9 {
                if i > 0 && i % 3 == 0 {
                    fixture.push(' ');
                }
                fixture.push(if bits & (1 << i) != 0 { 'A' } else { '.' });
            }
            let polygons = collect(&fixture, false);
            assert_coverage(&fixture, &polygons);
            assert_eq!(
                polygons.iter().map(|p| p.1).sum::<u64>(),
                u64::from(bits.count_ones())
            );
            for (_, _, rings) in polygons {
                let valid: bool = validate.query_row([wkb(&rings)], |r| r.get(0)).unwrap();
                assert!(valid, "binary neighborhood {fixture}");
            }
        }
    }
}
