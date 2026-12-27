//! Closed, flat, single geodatabases only. Copy to a new private directory
//! before asking GDAL to read anything. No driver ever sees the original.
use super::*;

fn component(name: &str) -> Result<()> {
    if matches!(name, "timestamps" | "gdb") {
        return Ok(());
    }
    if name.ends_with(".lock") {
        return Err(invalid(
            "Close the FileGDB writer and supply a copy without lock files",
        ));
    }
    let (stem, ext) = name.split_once('.').unwrap_or_default();
    let indexed = ext.strip_suffix(".atx").is_some_and(|n| {
        !n.is_empty() && n.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
    });
    if stem.len() != 9
        || !stem.starts_with('a')
        || !stem[1..].bytes().all(|b| b.is_ascii_hexdigit())
        || !(indexed
            || matches!(
                ext,
                "gdbtable" | "gdbtablx" | "gdbindexes" | "spx" | "freelist" | "atx"
            ))
    {
        return Err(invalid(
            "Unsupported FileGDB component. Supply one closed vector .gdb without nested folders, external assets or extra files.",
        ));
    }
    Ok(())
}

impl Builder<'_> {
    pub(super) fn geodatabase(&mut self, path: &Path, archive: bool) -> Result<()> {
        if archive {
            let mut zip = zip::ZipArchive::new(regular(path, MAX_ARCHIVE)?).map_err(io)?;
            if zip.len() > MAX_FILES + 1
                || zip.has_overlapping_files().map_err(io)?
                || zip
                    .decompressed_size()
                    .is_none_or(|s| s > u128::from(MAX_BYTES))
            {
                return Err(invalid(
                    "Use one non-overlapping .gdb.zip with at most 128 files and 512 MiB expanded",
                ));
            }
            let mut root = None;
            for i in 0..zip.len() {
                check(self.stop)?;
                let mut item = zip.by_index(i).map_err(io)?;
                let Some((directory, name)) = item.name().split_once('/') else {
                    return Err(invalid(
                        "Archive must contain a single top-level .gdb folder",
                    ));
                };
                if extension(Path::new(directory)) != "gdb"
                    || directory.starts_with('.')
                    || directory.contains([':', '\\'])
                    || item.is_symlink()
                    || item.enclosed_name().is_none()
                    || root.as_deref().is_some_and(|r| r != directory)
                {
                    return Err(invalid("Invalid path or mixed geodatabases in .gdb.zip"));
                }
                root = Some(directory.to_owned());
                if name.is_empty() && item.is_dir() && item.size() == 0 {
                    continue;
                }
                component(name)?;
                if !item.is_file() || item.size() > MAX_BYTES - self.bytes {
                    return Err(invalid("Invalid FileGDB member type or size"));
                }
                let member = name.to_owned();
                self.copy(&member, &mut item)?;
            }
        } else {
            if !path.symlink_metadata().map_err(io)?.is_dir() {
                return Err(invalid("Choose an unlinked .gdb directory"));
            }
            for entry in fs::read_dir(path).map_err(io)? {
                check(self.stop)?;
                let entry = entry.map_err(io)?;
                component(
                    entry
                        .file_name()
                        .to_str()
                        .ok_or_else(|| invalid("Invalid FileGDB component name"))?,
                )?;
                self.file(&entry.path())?;
            }
        }
        for required in ["a00000001.gdbtable", "a00000004.gdbtable"] {
            if !self.names.contains_key(required) {
                return Err(invalid(format!(
                    "FileGDB missing required catalog component {required}"
                )));
            }
        }
        let dest = self.root.path().join("snapshot.gdb");
        fs::create_dir(&dest).map_err(io)?;
        for (name, _, _) in self.names.values() {
            if let Some(stem) = name.strip_suffix(".gdbtable")
                && !self.names.contains_key(&format!("{stem}.gdbtablx"))
            {
                return Err(invalid(format!(
                    "Incomplete FileGDB. Missing index for {name}"
                )));
            }
            fs::rename(self.root.path().join(name), dest.join(name)).map_err(io)?;
        }
        Ok(())
    }
}
