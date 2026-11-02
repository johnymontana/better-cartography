//! A workbook is bounded before zip's name-indexed archive is constructed. That index
//! collapses duplicate central-directory filenames, including conflicting copies of a sheet.
use super::{Result, problem};
use std::{
    collections::BTreeSet,
    fs::File,
    io::{Read, Seek, SeekFrom},
};

const MAX_PARTS: usize = 2048;
const MAX_EXPANDED: u64 = 128 << 20;
fn u16_at(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([b[at], b[at + 1]])
}
fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

pub(super) fn validate(file: &mut File, stop: &mut dyn FnMut() -> bool) -> Result<usize> {
    let len = file.metadata().map_err(problem)?.len();
    let tail_len = len.min(22 + u64::from(u16::MAX)) as usize;
    file.seek(SeekFrom::End(-(tail_len as i64)))
        .map_err(problem)?;
    let mut tail = vec![0; tail_len];
    file.read_exact(&mut tail).map_err(problem)?;
    let mut valid = tail.windows(22).enumerate().rev().filter(|(at, h)| {
        h.starts_with(b"PK\x05\x06") && *at + 22 + usize::from(u16_at(h, 20)) == tail_len
    });
    let (at, end) = valid
        .next()
        .ok_or_else(|| problem("Unsupported or truncated workbook ZIP directory"))?;
    if valid.next().is_some()
        || u16_at(end, 4) != 0
        || u16_at(end, 6) != 0
        || u16_at(end, 8) != u16_at(end, 10)
    {
        return Err(problem("Ambiguous or multidisk workbook ZIP directory"));
    }
    let count = usize::from(u16_at(end, 10));
    let size = u64::from(u32_at(end, 12));
    let start = u64::from(u32_at(end, 16));
    let end_offset = len - tail_len as u64 + at as u64;
    if count == 0 || count > MAX_PARTS || start + size != end_offset {
        return Err(problem(
            "Unsupported workbook directory: expected a single classic ZIP with at most 2,048 parts",
        ));
    }
    file.seek(SeekFrom::Start(start)).map_err(problem)?;
    let mut pos = start;
    let mut names = BTreeSet::new();
    let mut expanded = 0;
    for _ in 0..count {
        if !stop() {
            return Err(problem("Workbook inspection cancelled"));
        }
        let mut header = [0; 46];
        file.read_exact(&mut header).map_err(problem)?;
        if !header.starts_with(b"PK\x01\x02")
            || u16_at(&header, 34) != 0
            || u32_at(&header, 42) as u64 >= start
        {
            return Err(problem(
                "Invalid or unsupported workbook part directory entry",
            ));
        }
        if u16_at(&header, 8) & 1 != 0 {
            return Err(problem("Password-protected workbook cannot be opened"));
        }
        expanded += u64::from(u32_at(&header, 24));
        let name_len = usize::from(u16_at(&header, 28));
        let skip = i64::from(u16_at(&header, 30)) + i64::from(u16_at(&header, 32));
        pos += 46 + name_len as u64 + skip as u64;
        if expanded > MAX_EXPANDED || pos > end_offset || !(1..=4096).contains(&name_len) {
            return Err(problem(
                "Workbook exceeds 128 MiB expanded or has an oversized part name or directory",
            ));
        }
        let mut name = vec![0; name_len];
        file.read_exact(&mut name).map_err(problem)?;
        name.make_ascii_lowercase();
        if !names.insert(name) {
            return Err(problem("Duplicate part name in workbook archive"));
        }
        file.seek(SeekFrom::Current(skip)).map_err(problem)?;
    }
    if pos != end_offset {
        return Err(problem(
            "Workbook ZIP entry count differs from its directory",
        ));
    }
    file.rewind().map_err(problem)?;
    Ok(count)
}
