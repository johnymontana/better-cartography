use super::{IntakeFormat, problem};
use crate::DataError;
use schemars::JsonSchema;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Component, Path, PathBuf},
};
use tempfile::TempDir;

/// Hard ceilings checked before and during copying or decompression.
#[derive(Clone, Copy, Debug, Serialize, JsonSchema)]
pub struct IntakeLimits {
    pub members: u32,
    pub member_bytes: u64,
    pub total_bytes: u64,
}
impl Default for IntakeLimits {
    fn default() -> Self {
        Self {
            members: 512,
            member_bytes: 2_u64 << 30,
            total_bytes: 4_u64 << 30,
        }
    }
}

pub use carto_core::intake::IntakeMember as FrozenMember;

pub struct FrozenIntake {
    directory: TempDir,
    pub(super) members: Vec<FrozenMember>,
    pub(super) container: Option<FrozenMember>,
    pub(super) datasets: Vec<String>,
}

/// Leave filesystem headroom for SQLite journals, allocation granularity and
/// a useful error even when another writer consumes space during an import.
pub(super) fn check_space(directory: &Path, bytes: u64) -> Result<(), DataError> {
    let path = std::ffi::CString::new(directory.as_os_str().as_encoded_bytes()).map_err(problem)?;
    let mut stat = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    if unsafe { libc::statvfs(path.as_ptr(), stat.as_mut_ptr()) } != 0 {
        return Err(problem(std::io::Error::last_os_error()));
    }
    let stat = unsafe { stat.assume_init() };
    let free = u128::from(stat.f_bavail) * u128::from(stat.f_frsize);
    if free < u128::from(bytes) + 64 * 1024 * 1024 {
        return Err(problem(format!(
            "Insufficient working space for {bytes} bytes. Choose a larger working folder."
        )));
    }
    Ok(())
}

fn regular(path: &Path) -> Result<fs::Metadata, DataError> {
    let meta = fs::symlink_metadata(path).map_err(problem)?;
    if !meta.file_type().is_file() {
        return Err(problem(format!(
            "Expected a local regular file at {}",
            path.display()
        )));
    }
    Ok(meta)
}

fn open_local(path: &Path) -> Result<File, DataError> {
    use std::os::unix::fs::OpenOptionsExt;
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(problem)?;
    if !file.metadata().map_err(problem)?.is_file() {
        return Err(problem("Dataset member is not a regular file"));
    }
    Ok(file)
}

type FileStamp = (u64, u64, u64, i64, i64);
fn stamp(metadata: &fs::Metadata) -> FileStamp {
    use std::os::unix::fs::MetadataExt;
    (
        metadata.dev(),
        metadata.ino(),
        metadata.len(),
        metadata.ctime(),
        metadata.ctime_nsec(),
    )
}

fn relative_name(path: &Path) -> Result<String, DataError> {
    let text = path
        .to_str()
        .ok_or_else(|| problem("Dataset member names must use UTF-8"))?;
    if text.len() > 1024
        || text.is_empty()
        || text.contains(['\\', ':', '\0'])
        || text.chars().any(char::is_control)
        || text
            .split('/')
            .any(|part| part.is_empty() || part == "." || part == ".." || part.len() > 255)
        || !path
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
    {
        return Err(problem(format!("Unsafe dataset member name {text:?}")));
    }
    Ok(text.to_owned())
}

/// Which siblings belong to this explicitly chosen main file.
fn sibling_names(path: &Path, format: IntakeFormat) -> Result<BTreeSet<String>, DataError> {
    let name = relative_name(Path::new(
        path.file_name()
            .ok_or_else(|| problem("A dataset needs a file name"))?,
    ))?
    .to_lowercase();
    let stem = path
        .file_stem()
        .and_then(|v| v.to_str())
        .ok_or_else(|| problem("Invalid dataset name"))?
        .to_lowercase();
    let suffixes: &[&str] = match format {
        IntakeFormat::Shapefile => &["shp", "dbf", "shx", "prj", "cpg"],
        IntakeFormat::Csv | IntakeFormat::Tsv => &["csvt", "prj"],
        IntakeFormat::GeoTiff => &["tfw", "tifw", "tiffw", "wld", "prj"],
        IntakeFormat::WorldImage => &["pgw", "pngw", "jgw", "jpgw", "jpegw", "wld", "prj"],
        _ => &[],
    };
    Ok(suffixes
        .iter()
        .map(|ext| format!("{stem}.{ext}"))
        .chain(format.is_raster().then(|| format!("{name}.aux.xml")))
        .chain(std::iter::once(name))
        .collect())
}

fn unsupported_sidecar(main: &str, format: IntakeFormat, key: &str) -> bool {
    (format == IntakeFormat::GeoPackage
        && ["-wal", "-journal"]
            .iter()
            .any(|suffix| key == format!("{main}{suffix}")))
        || (format.is_raster()
            && [".msk", ".aux"]
                .iter()
                .any(|suffix| key == format!("{main}{suffix}")))
}

fn inspect_siblings(
    parent: &Path,
    main: &str,
    format: IntakeFormat,
    wanted: &BTreeSet<String>,
    keep: &mut dyn FnMut() -> bool,
) -> Result<BTreeMap<String, FileStamp>, DataError> {
    let main = main.to_lowercase();
    let mut members = BTreeMap::new();
    let mut matched = BTreeSet::new();
    for entry in fs::read_dir(parent).map_err(problem)? {
        if !keep() {
            return Err(problem("Local intake cancelled"));
        }
        let entry = entry.map_err(problem)?;
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        let key = name.to_lowercase();
        if unsupported_sidecar(&main, format, &key) {
            return Err(problem(format!(
                "Unsupported active sidecar {name:?}. Close and checkpoint the database or materialize a self-contained raster before importing."
            )));
        }
        if !wanted.contains(&key) {
            continue;
        }
        if !matched.insert(key) {
            return Err(problem("Case-colliding dataset members"));
        }
        members.insert(name, stamp(&regular(&entry.path())?));
    }
    Ok(members)
}

impl FrozenIntake {
    pub(super) fn directory(&self) -> &Path {
        self.directory.path()
    }
    /// Freeze local primary files and their allowed sidecars. The caller chooses
    /// the scratch volume, cancellation callback and per-job ceilings. No GDAL
    /// driver sees the original directory or a path taken from an archive.
    pub fn open(
        path: &Path,
        scratch: &Path,
        limits: IntakeLimits,
        keep_going: &mut dyn FnMut() -> bool,
    ) -> Result<Self, DataError> {
        let ceiling = IntakeLimits::default();
        if limits.member_bytes > ceiling.member_bytes
            || limits.total_bytes > ceiling.total_bytes
            || limits.members > ceiling.members
        {
            return Err(problem(
                "Requested intake limits exceed the qualified ceilings",
            ));
        }
        let meta = regular(path)?;
        if meta.len() > limits.member_bytes {
            return Err(problem(
                "Input is larger than the qualified per-file byte limit",
            ));
        }
        let directory = tempfile::Builder::new()
            .prefix("carto-intake-")
            .tempdir_in(scratch)
            .map_err(problem)?;
        let mut frozen = Self {
            directory,
            members: vec![],
            container: None,
            datasets: vec![],
        };
        if path
            .extension()
            .and_then(|s| s.to_str())
            .is_some_and(|s| s.eq_ignore_ascii_case("zip"))
        {
            let mut input = open_local(path)?;
            let before = input.metadata().map_err(problem)?;
            if before.len() > limits.member_bytes {
                return Err(problem("ZIP exceeds the qualified compressed-byte budget"));
            }
            check_space(scratch, before.len())?;
            let mut archive = tempfile::tempfile_in(scratch).map_err(problem)?;
            let sha256 = copy_checked(&mut input, &mut archive, before.len(), keep_going)?;
            frozen.container = Some(FrozenMember {
                path: relative_name(Path::new(
                    path.file_name()
                        .ok_or_else(|| problem("Missing ZIP file name"))?,
                ))?,
                bytes: before.len(),
                sha256,
            });
            if stamp(&before) != stamp(&regular(path)?) {
                return Err(problem("The ZIP changed while its bytes were being staged"));
            }
            frozen.archive(archive, limits, keep_going)?;
        } else {
            let format = IntakeFormat::of(path)
                .ok_or_else(|| problem("This file format has no local intake adapter"))?;
            let wanted = sibling_names(path, format)?;
            let main = relative_name(Path::new(
                path.file_name()
                    .ok_or_else(|| problem("Missing file name"))?,
            ))?;
            let parent = path
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(Path::new("."));
            let members = inspect_siblings(parent, &main, format, &wanted, keep_going)?;
            for (name, before) in &members {
                let mut file = open_local(&parent.join(name))?;
                let observed = file.metadata().map_err(problem)?;
                if stamp(&observed) != *before {
                    return Err(problem(format!("{name} changed before staging")));
                }
                frozen.copy(name, &mut file, observed.len(), limits, keep_going)?;
            }
            if inspect_siblings(parent, &main, format, &wanted, keep_going)? != members {
                return Err(problem(
                    "Dataset or sidecar membership changed while staging",
                ));
            }
            if !frozen.members.iter().any(|m| m.path == main) {
                return Err(problem(
                    "The selected file changed before it could be staged",
                ));
            }
            frozen.container = frozen.members.iter().find(|m| m.path == main).cloned();
            frozen.datasets.push(main);
        }
        frozen.members.sort_by(|a, b| a.path.cmp(&b.path));
        frozen.datasets.sort();
        if frozen.datasets.is_empty() {
            return Err(problem("The collection contains no supported datasets"));
        }
        for member in &frozen.members {
            if member.path.to_lowercase().ends_with(".aux.xml") {
                super::pam::qualify(&frozen.directory.path().join(&member.path), member.bytes)?;
            }
        }
        for name in &frozen.datasets {
            if IntakeFormat::of(Path::new(name)) == Some(IntakeFormat::Shapefile) {
                for ext in ["shx", "dbf"] {
                    let sibling = Path::new(name).with_extension(ext);
                    if !frozen.members.iter().any(|m| {
                        sibling
                            .to_str()
                            .is_some_and(|s| m.path.eq_ignore_ascii_case(s))
                    }) {
                        return Err(problem(format!("{name} needs its .{ext} sidecar")));
                    }
                }
            }
        }
        Ok(frozen)
    }

    pub fn container(&self) -> &FrozenMember {
        self.container
            .as_ref()
            .expect("a completed local freeze includes its container")
    }
    pub fn members(&self) -> &[FrozenMember] {
        &self.members
    }
    pub fn snapshot_sha256(&self) -> Result<String, DataError> {
        carto_core::intake::snapshot_sha256(self.container(), &self.members).map_err(problem)
    }

    pub fn dataset_path(&self, name: &str) -> Result<PathBuf, DataError> {
        if !self.datasets.iter().any(|s| s == name) {
            return Err(problem("Dataset is absent from this intake snapshot"));
        }
        Ok(self.directory.path().join(name))
    }

    fn copy(
        &mut self,
        name: &str,
        input: &mut dyn Read,
        size: u64,
        limits: IntakeLimits,
        keep_going: &mut dyn FnMut() -> bool,
    ) -> Result<(), DataError> {
        let name = relative_name(Path::new(name))?;
        let total = self
            .members
            .iter()
            .try_fold(size, |sum, m| sum.checked_add(m.bytes));
        if self.members.len() >= limits.members as usize
            || size > limits.member_bytes
            || total.is_none_or(|n| n > limits.total_bytes)
        {
            return Err(problem(
                "Dataset exceeds the declared intake member or byte budget",
            ));
        }
        check_space(self.directory.path(), size)?;
        let dest = self.directory.path().join(&name);
        fs::create_dir_all(
            dest.parent()
                .ok_or_else(|| problem("Invalid dataset member"))?,
        )
        .map_err(problem)?;
        let mut output = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(dest)
            .map_err(problem)?;
        let sha256 = copy_checked(input, &mut output, size, keep_going)?;
        self.members.push(FrozenMember {
            path: name,
            bytes: size,
            sha256,
        });
        Ok(())
    }

    fn archive(
        &mut self,
        mut file: File,
        limits: IntakeLimits,
        keep_going: &mut dyn FnMut() -> bool,
    ) -> Result<(), DataError> {
        let entries = checked_archive(&mut file, limits)?;
        let mut archive = zip::ZipArchive::new(file).map_err(problem)?;
        if archive.len() != entries {
            return Err(problem(
                "ZIP directory has duplicate or inconsistent members",
            ));
        }
        let mut keys = BTreeSet::new();
        let mut total = 0_u64;
        let mut names = vec![];
        for index in 0..archive.len() {
            if !keep_going() {
                return Err(problem("Local intake cancelled"));
            }
            let item = archive.by_index_raw(index).map_err(problem)?;
            let name = relative_name(Path::new(
                item.name().strip_suffix('/').unwrap_or(item.name()),
            ))?;
            if !keys.insert(name.to_lowercase())
                || item.is_symlink()
                || item.encrypted()
                || item
                    .unix_mode()
                    .is_some_and(|m| !matches!(m & 0o170000, 0 | 0o100000 | 0o040000))
            {
                return Err(problem(format!(
                    "Duplicate, linked, special or encrypted ZIP member {name:?}"
                )));
            }
            total = total
                .checked_add(item.size())
                .ok_or_else(|| problem("ZIP byte count overflow"))?;
            if item.size() > limits.member_bytes || total > limits.total_bytes {
                return Err(problem("ZIP exceeds the declared expanded-byte budget"));
            }
            if item.is_dir() {
                continue;
            }
            if IntakeFormat::of(Path::new(&name)).is_some() {
                self.datasets.push(name.clone());
            }
            names.push((index, name));
        }
        let mut accepted = BTreeSet::new();
        for dataset in &self.datasets {
            let path = Path::new(dataset);
            let format = IntakeFormat::of(path).ok_or_else(|| problem("Unsupported dataset"))?;
            let parent = path.parent().unwrap_or(Path::new(""));
            for sibling in sibling_names(path, format)? {
                accepted.insert(parent.join(sibling).to_string_lossy().to_lowercase());
            }
            if let Some(key) = keys
                .iter()
                .find(|key| unsupported_sidecar(&dataset.to_lowercase(), format, key))
            {
                return Err(problem(format!(
                    "ZIP contains unqualified or active sidecar {key:?}"
                )));
            }
        }
        for (index, name) in names {
            if !accepted.contains(&name.to_lowercase()) {
                continue;
            }
            let mut item = archive.by_index(index).map_err(problem)?;
            let size = item.size();
            self.copy(&name, &mut item, size, limits, keep_going)?;
        }
        Ok(())
    }
}

/// Authenticate the standard single-disk directory before the ZIP reader allocates
/// one entry per advertised member. ZIP64 is outside this <=4 GiB profile.
fn checked_archive(file: &mut File, limits: IntakeLimits) -> Result<usize, DataError> {
    use std::io::{Seek, SeekFrom};
    let len = file.metadata().map_err(problem)?.len();
    let count = len.min(22 + u16::MAX as u64) as usize;
    file.seek(SeekFrom::End(-(count as i64))).map_err(problem)?;
    let mut tail = vec![0; count];
    file.read_exact(&mut tail).map_err(problem)?;
    let header = tail
        .windows(4)
        .rposition(|s| s == b"PK\x05\x06")
        .ok_or_else(|| problem("ZIP end directory is absent"))?;
    let data = tail
        .get(header..header + 22)
        .ok_or_else(|| problem("Truncated ZIP directory"))?;
    let u16_at = |i| u16::from_le_bytes([data[i], data[i + 1]]);
    let u32_at = |i| u32::from_le_bytes([data[i], data[i + 1], data[i + 2], data[i + 3]]);
    let entries = u16_at(10);
    let directory_size = u32_at(12);
    let offset = u32_at(16);
    let at = len - (count - header) as u64;
    if header
        .checked_sub(20)
        .is_some_and(|i| tail[i..].starts_with(b"PK\x06\x07"))
        || header + 22 + usize::from(u16_at(20)) != count
        || u16_at(4) != 0
        || u16_at(6) != 0
        || u16_at(8) != entries
        || entries == u16::MAX
        || u32::from(entries) > limits.members
        || directory_size > 4 * 1024 * 1024
        || u64::from(offset) + u64::from(directory_size) != at
    {
        return Err(problem(
            "Unsupported split, ZIP64, invalid or oversized ZIP directory",
        ));
    }
    file.rewind().map_err(problem)?;
    Ok(entries as usize)
}

fn copy_checked(
    input: &mut dyn Read,
    output: &mut dyn Write,
    size: u64,
    keep_going: &mut dyn FnMut() -> bool,
) -> Result<String, DataError> {
    let mut buffer = vec![0; 128 * 1024];
    let mut count = 0_u64;
    let mut digest = Sha256::new();
    loop {
        if !keep_going() {
            return Err(problem("Local intake cancelled"));
        }
        let n = input.read(&mut buffer).map_err(problem)?;
        if n == 0 {
            break;
        }
        count = count
            .checked_add(n as u64)
            .ok_or_else(|| problem("Dataset size overflow"))?;
        if count > size {
            return Err(problem("Dataset member expanded or changed during intake"));
        }
        digest.update(&buffer[..n]);
        output.write_all(&buffer[..n]).map_err(problem)?;
    }
    if count != size {
        return Err(problem("Truncated dataset member"));
    }
    Ok(format!("{:x}", digest.finalize()))
}
