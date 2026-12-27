//! A KMZ archive never supplies filesystem paths. Read one XML document
//! into bounded memory. Inspect every asset without decoding or loading it.
use super::*;
use std::{
    fs::File,
    io::{Cursor, Read},
};

const XML: u64 = 8 << 20;
const ARCHIVE: u64 = 16 << 20;
const TOTAL: u64 = 32 << 20;

fn io(e: impl std::fmt::Display) -> DataError {
    invalid(format!("Cannot read KML document: {e}"))
}

fn read(mut source: impl Read, limit: u64, stop: &AtomicBool) -> Result<Vec<u8>> {
    let mut data = Vec::new();
    let mut buffer = [0; 32 * 1024];
    loop {
        check(stop)?;
        let n = source.read(&mut buffer).map_err(io)?;
        if n == 0 {
            break;
        }
        if (data.len() + n) as u64 > limit {
            return Err(invalid("Exceeded KML or KMZ size limit"));
        }
        data.extend_from_slice(&buffer[..n]);
    }
    Ok(data)
}

pub(super) fn document(path: &Path, stop: &AtomicBool) -> Result<(String, usize)> {
    let plain = extension(path) == "kml";
    let bytes = read(
        File::open(path).map_err(io)?,
        if plain { XML } else { ARCHIVE },
        stop,
    )?;
    if plain {
        return Ok((String::from_utf8(bytes).map_err(io)?, 0));
    }
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).map_err(io)?;
    if archive.is_empty()
        || archive.len() > 128
        || archive.has_overlapping_files().map_err(io)?
        || archive
            .decompressed_size()
            .is_none_or(|n| n > u128::from(TOTAL))
    {
        return Err(invalid(
            "Use a KMZ with 1–128 separate members and at most 32 MiB expanded",
        ));
    }
    let mut names = BTreeSet::new();
    let mut xml = None;
    let mut remaining = TOTAL;
    let mut assets = 0;
    for index in 0..archive.len() {
        check(stop)?;
        let entry = archive.by_index(index).map_err(io)?;
        let name = entry.name();
        let clean = name.trim_end_matches('/');
        let mode = entry.unix_mode().unwrap_or_default() & 0o170000;
        if entry.is_symlink()
            || !matches!(mode, 0 | 0o100000 | 0o040000)
            || entry.enclosed_name().is_none()
            || clean.is_empty()
            || name.len() > 256
            || name.contains(['\\', ':', '%', '?', '#'])
            || name.chars().any(char::is_control)
            || clean
                .split('/')
                .any(|s| s.is_empty() || s.starts_with('.') || s.trim() != s)
            || clean.split('/').count() > 8
            || !names.insert(clean.to_lowercase())
        {
            return Err(invalid("Unsafe or ambiguous KMZ member path"));
        }
        if entry.is_dir() {
            if entry.size() != 0 {
                return Err(invalid("Unexpected data inside a directory entry"));
            }
            continue;
        }
        let kind = extension(Path::new(name));
        let kml = kind == "kml";
        if !entry.is_file()
            || !matches!(
                kind.as_str(),
                "kml" | "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "svg"
            )
        {
            return Err(invalid(
                "Only one KML document and inert image assets are supported in KMZ",
            ));
        }
        if kml && xml.is_some() {
            return Err(invalid("Choose a KMZ with exactly one KML document"));
        }
        let size = entry.size();
        let limit = remaining.min(if kml { XML } else { 4 << 20 });
        if size > limit {
            return Err(invalid(
                "KMZ exceeds 8 MiB per document, 4 MiB per icon or 32 MiB total",
            ));
        }
        let data = read(entry, limit, stop)?;
        if data.len() as u64 != size {
            return Err(invalid("KMZ member size mismatch"));
        }
        remaining -= size;
        if kml {
            xml = Some(String::from_utf8(data).map_err(io)?)
        } else {
            assets += 1;
        }
    }
    Ok((xml.ok_or_else(|| invalid("Missing KMZ document"))?, assets))
}
