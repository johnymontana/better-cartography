//! Only hand real paths in a fresh directory to native drivers. In particular,
//! skip PAM, VRT, SQLite journals, driver URI syntax and GDAL /vsi handlers.
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
};

use super::{DataError, Result, check, invalid};
mod gdb;

const MAX_BYTES: u64 = 512 * 1024 * 1024;
const MAX_FILES: usize = 128;
#[cfg(test)]
#[path = "snapshot_tests.rs"]
mod tests;
const MAX_ARCHIVE: u64 = 128 * 1024 * 1024;
pub(super) struct Snapshot {
    pub root: tempfile::TempDir,
    pub files: Vec<String>,
    pub bytes: u64,
    pub digest: String,
}

fn io(e: impl std::fmt::Display) -> DataError {
    invalid(format!("Cannot read local dataset: {e}"))
}

fn regular(path: &Path, limit: u64) -> Result<File> {
    let meta = path.symlink_metadata().map_err(io)?;
    if !meta.is_file() || meta.len() > limit {
        return Err(invalid(format!(
            "Expected a regular, unlinked file of at most {limit} bytes"
        )));
    }
    let mut options = File::options();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.open(path).map_err(io)?;
    if !file.metadata().map_err(io)?.is_file() {
        return Err(invalid("Expected a regular file"));
    }
    Ok(file)
}

struct Builder<'a> {
    root: tempfile::TempDir,
    names: BTreeMap<String, (String, u64, [u8; 32])>,
    bytes: u64,
    stop: &'a AtomicBool,
}

impl Builder<'_> {
    fn copy(&mut self, name: &str, mut reader: impl Read) -> Result<()> {
        if name.is_empty()
            || name.len() > 230
            || name.starts_with('.')
            || name.contains(['/', '\\', ':'])
            || name.chars().any(char::is_control)
            || self.names.len() >= MAX_FILES
            || self.names.contains_key(&name.to_lowercase())
        {
            return Err(invalid(
                "Ambiguous or unsafe filename, or more than 128 files",
            ));
        }
        let mut file = File::create_new(self.root.path().join(name)).map_err(io)?;
        let mut hash = Sha256::new();
        let mut buffer = vec![0; 64 * 1024];
        let mut size = 0;
        loop {
            check(self.stop)?;
            let count = reader.read(&mut buffer).map_err(io)?;
            if count == 0 {
                break;
            }
            size += count as u64;
            self.bytes += count as u64;
            if self.bytes > MAX_BYTES {
                return Err(invalid("Dataset exceeds 512 MiB expanded"));
            }
            hash.update(&buffer[..count]);
            file.write_all(&buffer[..count]).map_err(io)?;
        }
        self.names.insert(
            name.to_lowercase(),
            (name.into(), size, hash.finalize().into()),
        );
        Ok(())
    }

    fn archive(&mut self, path: &Path) -> Result<()> {
        let mut zip = zip::ZipArchive::new(regular(path, MAX_ARCHIVE)?).map_err(io)?;
        if zip.is_empty() || zip.len() > MAX_FILES {
            return Err(invalid("Choose a ZIP with 1 to 128 shapefile components"));
        }
        if zip.has_overlapping_files().map_err(io)?
            || zip
                .decompressed_size()
                .is_none_or(|size| size > u128::from(MAX_BYTES))
        {
            return Err(invalid(
                "Overlapping ZIP members or unbounded expanded size",
            ));
        }
        for i in 0..zip.len() {
            check(self.stop)?;
            let entry = zip.by_index(i).map_err(io)?;
            let name = entry.name().to_owned();
            let ext = extension(Path::new(&name));
            if !entry.is_file()
                || entry.is_symlink()
                || entry.enclosed_name().is_none()
                || entry.size() > MAX_BYTES - self.bytes
                || !SHAPE.contains(&ext.as_str())
            {
                return Err(invalid(
                    "ZIP must contain only flat, regular shapefile components within 512 MiB",
                ));
            }
            self.copy(&name, entry)?;
        }
        Ok(())
    }

    fn adjacent(&mut self, path: &Path, allowed: &[&str]) -> Result<()> {
        let parent = path
            .parent()
            .ok_or_else(|| invalid("Missing parent directory"))?;
        let mut components = Vec::new();
        for entry in fs::read_dir(parent).map_err(io)? {
            check(self.stop)?;
            let file = entry.map_err(io)?.path();
            if file.file_stem() == path.file_stem() && allowed.contains(&extension(&file).as_str())
            {
                if components.len() >= MAX_FILES {
                    return Err(invalid("Too many sidecar files"));
                }
                components.push(file);
            }
        }
        if !components.iter().any(|f| f == path) {
            return Err(invalid("Dataset disappeared"));
        }
        for f in components {
            self.file(&f)?;
        }
        Ok(())
    }

    fn file(&mut self, path: &Path) -> Result<()> {
        let name = path
            .file_name()
            .and_then(|s| s.to_str())
            .ok_or_else(|| invalid("Expected a UTF-8 filename"))?;
        self.copy(name, regular(path, MAX_BYTES)?)
    }
}

const SHAPE: &[&str] = &["shp", "shx", "dbf", "prj", "cpg"];
const TIFF: &[&str] = &["tif", "tiff", "tfw", "tifw", "wld", "prj"];

pub(super) fn extension(path: &Path) -> String {
    path.extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
}

impl Snapshot {
    pub fn capture(path: &Path, stop: &AtomicBool) -> Result<Self> {
        check(stop)?;
        if !path.is_absolute() || path.starts_with("/vsicurl") || path.to_str().is_none() {
            return Err(invalid("Select an absolute local file path"));
        }
        let mut b = Builder {
            root: tempfile::tempdir().map_err(io)?,
            names: BTreeMap::new(),
            bytes: 0,
            stop,
        };
        let ext = extension(path);
        if matches!(ext.as_str(), "parquet" | "geoparquet")
            && (path.is_dir()
                || path.ancestors().skip(1).any(|p| {
                    p.file_name()
                        .and_then(|s| s.to_str())
                        .is_some_and(|name| name.contains('='))
                })
                || path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .is_some_and(|n| n.starts_with("part-")))
        {
            return Err(invalid(
                "Choose a standalone Parquet file. Directories, Hive partitions and part files are unsupported.",
            ));
        }
        let geodatabase = ext == "gdb"
            || (ext == "zip"
                && path
                    .file_stem()
                    .is_some_and(|stem| extension(Path::new(stem)) == "gdb"));
        if geodatabase {
            b.geodatabase(path, ext == "zip")?;
        } else {
            match ext.as_str() {
                "kml" | "kmz" => {
                    let limit = if ext == "kml" { 8 << 20 } else { 16 << 20 };
                    b.copy(
                        path.file_name()
                            .and_then(|s| s.to_str())
                            .ok_or_else(|| invalid("Missing KML filename"))?,
                        regular(path, limit)?,
                    )?;
                    if b.bytes > limit {
                        return Err(invalid("KML or KMZ grew beyond its import limit"));
                    }
                }
                "gpx" => {
                    let name = path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .ok_or_else(|| invalid("Expected GPX filename"))?;
                    b.copy(name, regular(path, super::gpx::MAX_BYTES as u64)?)?;
                }
                "zip" => b.archive(path)?,
                "shp" => b.adjacent(path, SHAPE)?,
                "tif" | "tiff" => b.adjacent(path, TIFF)?,
                "gpkg" => {
                    for suffix in ["-wal", "-journal"] {
                        if PathBuf::from(format!("{}{suffix}", path.display()))
                            .try_exists()
                            .map_err(io)?
                        {
                            return Err(invalid(
                                "Close the GeoPackage writer and checkpoint pending changes before import",
                            ));
                        }
                    }
                    b.file(path)?;
                }
                "json" | "geojson" | "csv" | "tsv" | "xlsx" | "parquet" | "geoparquet" => {
                    b.file(path)?
                }
                _ => return Err(invalid("No qualified local adapter for this format")),
            }
        }
        let mut files = Vec::new();
        let mut hash = Sha256::new();
        for (name, size, digest) in b.names.values() {
            hash.update((name.len() as u64).to_le_bytes());
            hash.update(name);
            hash.update(size.to_le_bytes());
            hash.update(digest);
            let file = Path::new(name);
            let kind = extension(file);
            if geodatabase {
                continue;
            } else if ext == "zip" || ext == "shp" {
                for required in ["shp", "shx", "dbf"] {
                    let peer = file
                        .with_extension(required)
                        .to_string_lossy()
                        .to_lowercase();
                    let Some((found, _, _)) = b.names.get(&peer) else {
                        return Err(invalid(format!("Missing shapefile sidecar {peer}")));
                    };
                    if Path::new(found).file_stem() != file.file_stem() {
                        return Err(invalid("Inconsistent shapefile component names"));
                    }
                }
                if kind == "shp" {
                    files.push(name.clone());
                }
            } else if kind == ext {
                files.push(name.clone());
            }
        }
        if geodatabase {
            files.push("snapshot.gdb".into())
        }
        if files.is_empty() {
            return Err(invalid("Dataset contains no readable layers"));
        }
        Ok(Self {
            root: b.root,
            files,
            bytes: b.bytes,
            digest: format!("{:x}", hash.finalize()),
        })
    }
}
