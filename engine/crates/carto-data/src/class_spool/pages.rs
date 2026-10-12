//! Small explicit page cache for private fixed-address topology files. No mmap,
//! process-global cache, or allocation proportional to the classified raster.
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;

use carto_terrain::{TerrainMemoryReservation, TerrainReadControl, TerrainReadError};

use super::{Result, fail, io};
const PAGE: usize = 65_536;
const SLOTS: usize = 4;

struct Page {
    index: Option<u64>,
    bytes: Vec<u8>,
    dirty: bool,
    stamp: u64,
}

pub(super) struct PagedFile {
    file: File,
    len: u64,
    pages: Vec<Page>,
    clock: u64,
    control: TerrainReadControl,
    _memory: TerrainMemoryReservation,
}
impl PagedFile {
    pub fn new(path: &Path, len: u64, control: &TerrainReadControl) -> Result<Self> {
        control.check_cancelled()?;
        // Four simultaneously retained pages plus Vec metadata/path/file state.
        let memory = control.reserve_bytes((SLOTS * PAGE + 4096) as u64)?;
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(path)
            .map_err(io)?;
        file.set_len(len).map_err(io)?;
        let mut pages = Vec::new();
        pages
            .try_reserve_exact(SLOTS)
            .map_err(|e| TerrainReadError::AllocationFailed(e.to_string()))?;
        for _ in 0..SLOTS {
            let mut bytes = Vec::new();
            bytes
                .try_reserve_exact(PAGE)
                .map_err(|e| TerrainReadError::AllocationFailed(e.to_string()))?;
            if bytes.capacity() > PAGE {
                return Err(fail(
                    "topology page allocator exceeded its admitted capacity",
                ));
            }
            bytes.resize(PAGE, 0);
            pages.push(Page {
                index: None,
                bytes,
                dirty: false,
                stamp: 0,
            });
        }
        Ok(Self {
            file,
            len,
            pages,
            clock: 0,
            control: control.clone(),
            _memory: memory,
        })
    }
    fn flush_slot(&mut self, slot: usize) -> Result<()> {
        let page = &mut self.pages[slot];
        if page.dirty {
            let start = page
                .index
                .ok_or_else(|| fail("dirty topology page has no address"))?
                * PAGE as u64;
            let count = (self.len - start).min(PAGE as u64) as usize;
            self.file.seek(SeekFrom::Start(start)).map_err(io)?;
            self.file.write_all(&page.bytes[..count]).map_err(io)?;
            page.dirty = false;
        }
        Ok(())
    }
    fn slot(&mut self, index: u64) -> Result<usize> {
        self.control.check_cancelled()?;
        // At most a bounded job's recorded operations; overflow rejects instead
        // of changing eviction behavior or touching unbounded state.
        self.clock = self
            .clock
            .checked_add(1)
            .ok_or_else(|| fail("topology page clock overflow"))?;
        if let Some(slot) = self.pages.iter().position(|page| page.index == Some(index)) {
            self.pages[slot].stamp = self.clock;
            return Ok(slot);
        }
        let slot = self
            .pages
            .iter()
            .position(|page| page.index.is_none())
            .unwrap_or_else(|| {
                self.pages
                    .iter()
                    .enumerate()
                    .min_by_key(|(_, page)| page.stamp)
                    .map(|(slot, _)| slot)
                    .expect("fixed nonempty cache")
            });
        self.flush_slot(slot)?;
        let start = index
            .checked_mul(PAGE as u64)
            .ok_or_else(|| fail("topology page offset overflow"))?;
        if start >= self.len {
            return Err(fail("topology page read outside admitted file"));
        }
        let count = (self.len - start).min(PAGE as u64) as usize;
        let page = &mut self.pages[slot];
        self.file.seek(SeekFrom::Start(start)).map_err(io)?;
        self.file.read_exact(&mut page.bytes[..count]).map_err(io)?;
        page.bytes[count..].fill(0);
        page.index = Some(index);
        page.stamp = self.clock;
        page.dirty = false;
        Ok(slot)
    }
    pub fn read<const N: usize>(&mut self, offset: u64) -> Result<[u8; N]> {
        if offset
            .checked_add(N as u64)
            .is_none_or(|end| end > self.len)
        {
            return Err(fail("topology read exceeds admitted file"));
        }
        let mut result = [0; N];
        let mut done = 0;
        while done < N {
            let position = offset + done as u64;
            let within = (position % PAGE as u64) as usize;
            let count = (N - done).min(PAGE - within);
            let slot = self.slot(position / PAGE as u64)?;
            result[done..done + count]
                .copy_from_slice(&self.pages[slot].bytes[within..within + count]);
            done += count;
        }
        Ok(result)
    }
    pub fn write(&mut self, offset: u64, bytes: &[u8]) -> Result<()> {
        if offset
            .checked_add(bytes.len() as u64)
            .is_none_or(|end| end > self.len)
        {
            return Err(fail("topology write exceeds admitted file"));
        }
        let mut done = 0;
        while done < bytes.len() {
            let position = offset + done as u64;
            let within = (position % PAGE as u64) as usize;
            let count = (bytes.len() - done).min(PAGE - within);
            let slot = self.slot(position / PAGE as u64)?;
            self.pages[slot].bytes[within..within + count]
                .copy_from_slice(&bytes[done..done + count]);
            self.pages[slot].dirty = true;
            done += count;
        }
        Ok(())
    }
    /// Initialize a two-byte sentinel using already charged page storage. Call
    /// only before any random access; all initial page identities remain empty.
    pub fn initialize_u16(&mut self, value: u16) -> Result<()> {
        if !self.len.is_multiple_of(2) || self.pages.iter().any(|p| p.index.is_some()) {
            return Err(fail("topology sentinel initialization must precede reads"));
        }
        let bytes = value.to_le_bytes();
        for pair in self.pages[0].bytes.chunks_exact_mut(2) {
            pair.copy_from_slice(&bytes);
        }
        self.file.seek(SeekFrom::Start(0)).map_err(io)?;
        let mut remaining = self.len;
        while remaining > 0 {
            self.control.check_cancelled()?;
            let count = remaining.min(PAGE as u64) as usize;
            self.file
                .write_all(&self.pages[0].bytes[..count])
                .map_err(io)?;
            remaining -= count as u64;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cross_page_eviction_preserves_bytes_and_releases_all_reservations() {
        let dir = tempfile::tempdir().unwrap();
        let control = TerrainReadControl::new(2 * 1024 * 1024).unwrap();
        let mut file =
            PagedFile::new(&dir.path().join("pages"), (9 * PAGE) as u64, &control).unwrap();
        file.initialize_u16(65534).unwrap();
        assert_eq!(file.read::<2>(0).unwrap(), 65534u16.to_le_bytes());
        for i in 1..9 {
            file.write((i * PAGE - 1) as u64, &[i as u8, 99, i as u8])
                .unwrap();
        }
        for i in (1..9).rev() {
            assert_eq!(
                file.read::<3>((i * PAGE - 1) as u64).unwrap(),
                [i as u8, 99, i as u8]
            );
        }
        assert!(file.read::<8>((9 * PAGE - 2) as u64).is_err());
        drop(file);
        assert_eq!(control.used_bytes(), 0);
    }
}
