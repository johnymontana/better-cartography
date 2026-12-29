//! Decode a verified HydroSHEDS archive into a private staging directory.
//! The caller pins the compressed file, expected component bytes and stem.
//! No member path is used as an output path. Leave indices, XML and PDFs out.
use std::{
    fs::File,
    io::{self, Read, Write},
    path::{Path, PathBuf},
};
use zip::ZipArchive;

const PARTS: [&str; 4] = ["shp", "shx", "dbf", "prj"];
const INVALID: &str = "HydroSHEDS archive components differ from the reviewed release";

pub fn unpack(
    archive: &Path,
    directory: &Path,
    stem: &str,
    expected: u64,
    mut cancelled: impl FnMut() -> bool,
) -> io::Result<PathBuf> {
    if stem.is_empty()
        || !stem.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        || expected > 450 * 1024 * 1024
    {
        return Err(io::Error::other(INVALID));
    }
    let mut archive = ZipArchive::new(File::open(archive)?)?;
    if archive.len() > 32 {
        return Err(io::Error::other(INVALID));
    }
    let mut found = [false; PARTS.len()];
    let mut remaining = expected;
    let mut buf = [0_u8; 65536];
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i)?;
        if entry.is_dir() {
            continue;
        }
        let name = entry
            .enclosed_name()
            .ok_or_else(|| io::Error::other(INVALID))?;
        let Some(part) = PARTS
            .iter()
            .position(|ext| name.extension().is_some_and(|v| v == *ext))
        else {
            continue;
        };
        if found[part]
            || entry.is_symlink()
            || name.file_stem().is_none_or(|v| v != stem)
            || entry.size() == 0
            || entry.size() > remaining
            || (PARTS[part] == "prj" && entry.size() > 4096)
        {
            return Err(io::Error::other(INVALID));
        }
        found[part] = true;
        let mut dst = File::create_new(directory.join(stem).with_extension(PARTS[part]))?;
        let mut left = entry.size();
        remaining -= left;
        loop {
            if cancelled() {
                return Err(io::Error::other("cancelled"));
            }
            let n = entry.read(&mut buf)?;
            if n == 0 {
                break;
            }
            left = left
                .checked_sub(n as u64)
                .ok_or_else(|| io::Error::other(INVALID))?;
            dst.write_all(&buf[..n])?;
        }
        if left != 0 {
            return Err(io::Error::other(INVALID));
        }
    }
    if remaining != 0 || found.contains(&false) {
        return Err(io::Error::other(INVALID));
    }
    Ok(directory.join(stem).with_extension("shp"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hydro_zip_fails_closed_on_unexpected_members_lengths_and_stop() {
        let decode = |extra: &str, expected, stop| {
            let temp = tempfile::tempdir().unwrap();
            let path = temp.path().join("source.zip");
            let mut zip = zip::ZipWriter::new(File::create(&path).unwrap());
            for name in ["hydro.shp", "hydro.shx", "hydro.dbf", "hydro.prj", extra] {
                zip.start_file(name, zip::write::SimpleFileOptions::default())
                    .unwrap();
                zip.write_all(b"x").unwrap();
            }
            drop(zip.finish().unwrap());
            let result = unpack(&path, temp.path(), "hydro", expected, || stop);
            assert!(!temp.path().join("note.pdf").exists());
            result.is_ok()
        };
        assert!(decode("note.pdf", 4, false));
        for unexpected in [
            "elsewhere/other.shp",
            "elsewhere/hydro.shp",
            "../escape.prj",
        ] {
            assert!(!decode(unexpected, 5, false));
        }
        assert!(!decode("note.pdf", 3, false));
        assert!(!decode("note.pdf", 5, false));
        assert!(!decode("note.pdf", 4, true));
    }
}
