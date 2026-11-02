//! Source resolution/fingerprints. All native errors stay outside durable URLs.
use std::cell::RefCell;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use carto_core::terrain::{
    SourceRevision, TerrainDependency, TerrainDependencyState, TerrainLocation,
};
use carto_terrain::{TerrainMemoryReservation, TerrainReadControl, TerrainReadError};
use quick_xml::events::{BytesText, Event};
use quick_xml::{Reader, Writer};
use sha2::{Digest, Sha256};

use super::range_vsi::RemoteObject;
use super::{Result, TerrainResolver, TerrainSourceRequest, invalid};

const MAX_VRT: u64 = 4 * 1024 * 1024;
const MAX_MEMBERS: usize = 4096;
#[derive(Clone)]
pub(crate) struct FileStamp {
    path: PathBuf,
    length: u64,
    modified: Option<SystemTime>,
    #[cfg(unix)]
    file_id: (u64, u64),
    #[cfg(unix)]
    ctime: (i64, i64),
}
impl FileStamp {
    pub(crate) fn read(path: &Path) -> Result<Self> {
        let metadata = fs::metadata(path).map_err(|error| {
            if error.kind() == std::io::ErrorKind::PermissionDenied {
                source_read_io(error)
            } else {
                invalid(format!("Local elevation file is unavailable: {}. Restore the exact recorded file at this path, or import a new terrain layer with the replacement DEM.", path.display()))
            }
        })?;
        if !metadata.is_file() {
            return Err(invalid(format!(
                "Elevation source must be a regular file: {}. Restore the exact recorded file, or import a new terrain layer with the replacement DEM.",
                path.display()
            )));
        }
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        Ok(Self {
            path: path.into(),
            length: metadata.len(),
            modified: metadata.modified().ok(),
            #[cfg(unix)]
            file_id: (metadata.dev(), metadata.ino()),
            #[cfg(unix)]
            ctime: (metadata.ctime(), metadata.ctime_nsec()),
        })
    }
    pub(crate) fn check(&self) -> Result<()> {
        reject_sidecars(&self.path)?;
        let now = Self::read(&self.path)?;
        let equal = now.length == self.length && now.modified == self.modified;
        #[cfg(unix)]
        let equal = equal && now.file_id == self.file_id && now.ctime == self.ctime;
        if equal {
            Ok(())
        } else {
            Err(TerrainReadError::SourceChanged(format!(
                "Local elevation file changed: {}. Restore the exact recorded file, or import a new terrain layer with the replacement DEM.",
                self.path.display()
            )))
        }
    }
}
#[derive(Clone)]
pub(crate) struct AcquiredSource {
    pub path: PathBuf,
    pub native_scratch_bytes: u64,
    pub revision: Option<SourceRevision>,
    pub members: Arc<Vec<TerrainDependency>>,
    pub remotes: Vec<Arc<RemoteObject>>,
    pub locals: Arc<Vec<FileStamp>>,
    pub metadata: Arc<Vec<Arc<TerrainMemoryReservation>>>,
}
impl AcquiredSource {
    pub fn check(&self) -> Result<()> {
        for source in &self.remotes {
            source.check()?;
        }
        for source in self.locals.iter() {
            source.check()?;
        }
        Ok(())
    }
    pub fn rebind(&self, control: &TerrainReadControl, staging: &Path) -> Result<Self> {
        for local in self.locals.iter() {
            local.check()?;
        }
        let mut result = self.clone();
        result.remotes = self.remotes.iter().map(|r| r.rebind(control)).collect();
        let mut replacements: Vec<(String, String)> = self
            .remotes
            .iter()
            .zip(&result.remotes)
            .map(|(a, b)| (a.path.clone(), b.path.clone()))
            .collect();
        if let Some(remote) = self.root_remote() {
            result.path = PathBuf::from(
                &result.remotes[self
                    .remotes
                    .iter()
                    .position(|r| Arc::ptr_eq(r, &remote))
                    .expect("root remote")]
                .path,
            );
        } else if !replacements.is_empty() {
            let parent = self
                .path
                .parent()
                .ok_or_else(|| invalid("staged VRT directory unavailable"))?;
            let files: Vec<_> = fs::read_dir(parent)
                .map_err(|_| invalid("staged VRT directory unavailable"))?
                .filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| p.extension().is_some_and(|e| e == "vrt"))
                .collect();
            for path in &files {
                let next = staging.join(
                    path.file_name()
                        .ok_or_else(|| invalid("invalid VRT staging name"))?,
                );
                replacements.push((
                    path.to_string_lossy().into_owned(),
                    next.to_string_lossy().into_owned(),
                ));
            }
            for path in &files {
                let mut xml =
                    fs::read_to_string(path).map_err(|_| invalid("staged VRT unavailable"))?;
                for (old, new) in &replacements {
                    xml = xml.replace(
                        quick_xml::escape::escape(old).as_ref(),
                        quick_xml::escape::escape(new).as_ref(),
                    );
                }
                fs::write(staging.join(path.file_name().expect("VRT filename")), xml)
                    .map_err(|_| invalid("cannot bind VRT to execution job"))?;
            }
            result.path = staging.join(
                self.path
                    .file_name()
                    .ok_or_else(|| invalid("invalid VRT staging filename"))?,
            );
        }
        Ok(result)
    }
    pub fn root_remote(&self) -> Option<Arc<RemoteObject>> {
        self.remotes
            .iter()
            .find(|r| Path::new(&r.path) == self.path)
            .cloned()
    }
}

fn source_read_io(error: std::io::Error) -> TerrainReadError {
    // Keep an operational read failure distinct from evidence of changed input.
    // Native/OS error strings may contain arbitrary, unbounded details; the
    // reopener supplies the recorded source identity around this bounded reason.
    let reason = match error.kind() {
        std::io::ErrorKind::PermissionDenied => "permission denied",
        std::io::ErrorKind::NotFound => "file is no longer available",
        std::io::ErrorKind::Interrupted => "read was interrupted",
        std::io::ErrorKind::UnexpectedEof => "file ended during the read",
        _ => "I/O read failed",
    };
    TerrainReadError::Io(format!(
        "Cannot read elevation file: {reason}. Check that the recorded file and its containing folders are available and readable, then verify again."
    ))
}

pub(crate) fn sha_file(path: &Path, control: &TerrainReadControl) -> Result<String> {
    let _memory = control.reserve_bytes(64 * 1024)?;
    let mut buffer = super::filled_buffer(64 * 1024, 0u8)?;
    let mut file = File::open(path).map_err(source_read_io)?;
    let mut hash = Sha256::new();
    loop {
        control.check_cancelled()?;
        let n = file.read(&mut buffer).map_err(source_read_io)?;
        if n == 0 {
            break;
        }
        hash.update(&buffer[..n]);
    }
    Ok(format!("{:x}", hash.finalize()))
}
pub(crate) fn sha_bytes(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

pub(crate) fn resolve_url(url: &str, resolver: &TerrainResolver) -> Result<String> {
    let parsed = url::Url::parse(url).map_err(|_| invalid("invalid durable terrain URL"))?;
    if parsed.scheme() != "https"
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
    {
        return Err(invalid(
            "durable terrain URLs must be HTTPS without credentials, query or fragment; use the ephemeral resolver",
        ));
    }
    match &resolver.url_resolver {
        Some(resolve) => resolve(url),
        None => Ok(url.into()),
    }
}
pub(crate) fn local_path(
    location: &TerrainLocation,
    resolver: &TerrainResolver,
) -> Result<PathBuf> {
    match location {
        TerrainLocation::LinkedFile { path } => {
            fs::canonicalize(path).map_err(|error| {
                if error.kind() == std::io::ErrorKind::PermissionDenied {
                    source_read_io(error)
                } else {
                    invalid(format!("Linked elevation file is unavailable: {path}. Restore the exact recorded file at this path, or import a new terrain layer with the replacement DEM."))
                }
            })
        }
        TerrainLocation::Managed { file } => {
            if !file.path.starts_with("assets/terrain/")
                || Path::new(&file.path)
                    .components()
                    .any(|c| !matches!(c, std::path::Component::Normal(_)))
            {
                return Err(invalid("unsafe managed terrain path"));
            }
            let package = resolver
                .package_dir
                .as_ref()
                .ok_or_else(|| invalid("managed source needs its package directory"))?;
            let base = fs::canonicalize(package).map_err(|error| {
                if error.kind() == std::io::ErrorKind::PermissionDenied {
                    source_read_io(error)
                } else {
                    invalid("package directory unavailable")
                }
            })?;
            let path = fs::canonicalize(base.join(&file.path))
                .map_err(|error| {
                    if error.kind() == std::io::ErrorKind::PermissionDenied {
                        source_read_io(error)
                    } else {
                        invalid(format!("Managed terrain file is unavailable: {}. Restore this package asset from an intact copy, or import a new terrain layer with the replacement DEM.", file.path))
                    }
                })?;
            if !path.starts_with(&base) {
                return Err(invalid("managed terrain file escapes its package"));
            }
            Ok(path)
        }
        _ => Err(invalid("expected a local elevation source")),
    }
}

pub(crate) struct AcquisitionFailure {
    pub error: TerrainReadError,
    pub member: Option<FailedAcquisitionMember>,
}
pub(crate) struct FailedAcquisitionMember {
    pub key: String,
    pub location: TerrainLocation,
}
pub(crate) fn acquire(
    request: &TerrainSourceRequest,
    resolver: &TerrainResolver,
    staging: &Path,
    prepare: bool,
    control: &TerrainReadControl,
) -> Result<AcquiredSource> {
    acquire_detailed(request, resolver, staging, prepare, control).map_err(|failure| failure.error)
}
pub(crate) fn acquire_detailed(
    request: &TerrainSourceRequest,
    resolver: &TerrainResolver,
    staging: &Path,
    prepare: bool,
    control: &TerrainReadControl,
) -> std::result::Result<AcquiredSource, Box<AcquisitionFailure>> {
    let failure = RefCell::new(None);
    let result = (|| {
        if let TerrainLocation::TerrainTiles { .. } = request.location {
            return super::terrain_png::acquire_tiles(request, resolver, staging, control);
        }
        request
            .location
            .validate()
            .map_err(|e| invalid(e.to_string()))?;
        let mut stack = Vec::new();
        let mut members = 0usize;
        let context = AcquisitionContext {
            resolver,
            staging,
            prepare,
            control,
            failure: &failure,
        };
        acquire_one(request, &context, "root", None, &mut stack, &mut members)
    })();
    result.map_err(|error| {
        Box::new(AcquisitionFailure {
            error,
            member: failure.into_inner(),
        })
    })
}

/// Job-wide inputs stay fixed while each VRT child advances its identity and
/// bounded traversal state.
struct AcquisitionContext<'a> {
    failure: &'a RefCell<Option<FailedAcquisitionMember>>,
    resolver: &'a TerrainResolver,
    staging: &'a Path,
    prepare: bool,
    control: &'a TerrainReadControl,
}
fn acquire_one(
    request: &TerrainSourceRequest,
    context: &AcquisitionContext<'_>,
    key: &str,
    parent: Option<&str>,
    stack: &mut Vec<String>,
    visited: &mut usize,
) -> Result<AcquiredSource> {
    let AcquisitionContext {
        resolver,
        staging,
        prepare,
        control,
        failure,
    } = *context;
    control.check_cancelled()?;
    *visited += 1;
    if *visited > MAX_MEMBERS {
        return Err(invalid("VRT dependency count exceeds 4096"));
    }
    let request_bytes = encoded_size(request, 64 * 1024)?;
    let metadata = Arc::new(control.reserve_bytes(request_bytes * 4 + 4096)?);
    if stack.len() >= 16 {
        return Err(invalid("VRT dependency depth exceeds 16"));
    }
    let (path, revision, remotes, locals) = match &request.location {
        TerrainLocation::LinkedFile { .. } | TerrainLocation::Managed { .. } => {
            (|| -> Result<_> {
                let path = local_path(&request.location, resolver)?;
                reject_sidecars(&path)?;
                let stamp = FileStamp::read(&path)?;
                let revision =
                    if prepare || matches!(request.location, TerrainLocation::Managed { .. }) {
                        Some(SourceRevision::Sha256 {
                            value: sha_file(&path, control)?,
                        })
                    } else {
                        None
                    };
                stamp.check()?;
                if let TerrainLocation::Managed { file } = &request.location
                    && (revision
                        != Some(SourceRevision::Sha256 {
                            value: file.sha256.clone(),
                        })
                        || stamp.length != file.bytes)
                {
                    return Err(TerrainReadError::SourceChanged(
                        "managed elevation hash/length mismatch".into(),
                    ));
                }
                // GDAL reads the resolved path. A VRT can name its child via a
                // symlink, which must still resolve to those same verified bytes
                // when the prepared result is published.
                let mut locals = vec![stamp];
                if let TerrainLocation::LinkedFile { path: linked } = &request.location
                    && Path::new(linked) != path
                {
                    let mut link = locals[0].clone();
                    link.path = linked.into();
                    link.check()?;
                    locals.push(link);
                }
                Ok((path, revision, Vec::new(), locals))
            })()
            .map_err(|error| {
                if matches!(
                    error,
                    TerrainReadError::InvalidSource(_) | TerrainReadError::SourceChanged(_)
                ) {
                    *failure.borrow_mut() = Some(FailedAcquisitionMember {
                        key: key.to_owned(),
                        location: request.location.clone(),
                    });
                }
                error
            })?
        }
        TerrainLocation::Https { url } => {
            let remote = RemoteObject::pin(
                resolve_url(url, resolver)?,
                request.expected_revision.as_ref(),
                control,
            )?;
            (
                PathBuf::from(&remote.path),
                Some(remote.revision.clone()),
                vec![remote],
                Vec::new(),
            )
        }
        _ => {
            return Err(invalid(
                "legacy or unsupported elevation source must be resolved explicitly",
            ));
        }
    };
    if prepare
        && request
            .expected_revision
            .as_ref()
            .is_some_and(|expected| Some(expected) != revision.as_ref())
    {
        if matches!(
            request.location,
            TerrainLocation::LinkedFile { .. } | TerrainLocation::Managed { .. }
        ) {
            *failure.borrow_mut() = Some(FailedAcquisitionMember {
                key: key.to_owned(),
                location: request.location.clone(),
            });
        }
        return Err(TerrainReadError::SourceChanged(
            "Source fingerprint differs from its recorded revision. Restore the exact recorded file, or import a new terrain layer with the replacement DEM.".into(),
        ));
    }
    let identity = match &request.location {
        TerrainLocation::Https { url } => url.clone(),
        _ => path.to_string_lossy().into_owned(),
    };
    if stack.contains(&identity) {
        return Err(invalid("VRT dependency cycle"));
    }
    let mut result = AcquiredSource {
        path: path.clone(),
        native_scratch_bytes: 0,
        revision: revision.clone(),
        members: Arc::new(Vec::new()),
        remotes,
        locals: Arc::new(locals),
        metadata: Arc::new(vec![metadata]),
    };
    if let Some(revision) = revision {
        Arc::get_mut(&mut result.members)
            .expect("unique preparation metadata")
            .push(TerrainDependency {
                key: key.into(),
                parent: parent.map(str::to_owned),
                location: request.location.clone(),
                tile: None,
                state: TerrainDependencyState::Present {
                    revision,
                    managed_file: None,
                },
                provenance: request.provenance.clone(),
            });
    }
    let vrt = if result.remotes.is_empty() {
        let mut head = [0u8; 4096];
        let n = File::open(&path)
            .and_then(|mut f| f.read(&mut head))
            .map_err(source_read_io)?;
        // Only TIFF magic can bypass the bounded XML/dependency parser. This
        // also catches a VRT hidden behind another suffix or long XML preamble.
        !matches!(
            head.get(..4).filter(|_| n >= 4),
            Some(b"II*\0" | b"MM\0*" | b"II+\0" | b"MM\0+")
        )
    } else {
        matches!(&request.location,TerrainLocation::Https{url} if url.to_ascii_lowercase().ends_with(".vrt"))
    };
    if !vrt {
        let scratch = super::native::scratch_bound(&path, control);
        result.check()?;
        result.native_scratch_bytes = scratch?;
        return Ok(result);
    }
    // VRT is control metadata, bounded independently of the raster payload.
    if !result.remotes.is_empty() {
        return Err(invalid(
            "remote VRT XML must be acquired locally with explicit pinned children before preparation",
        ));
    }
    let length = fs::metadata(&path)
        .map_err(|_| invalid("VRT file unavailable"))?
        .len();
    if length > MAX_VRT {
        return Err(invalid("VRT control metadata exceeds 4 MiB"));
    }
    let _memory = control.reserve_bytes(length.saturating_mul(4))?;
    let xml = fs::read(&path).map_err(|_| invalid("VRT read failed"))?;
    let mut reader = Reader::from_reader(xml.as_slice());
    let mut writer = Writer::new(super::buffer(xml.len())?);
    let mut in_filename = false;
    let mut relative = false;
    let mut child_index = 0usize;
    let mut source_windows: Vec<VrtSourceWindow> = Vec::new();
    stack.push(identity);
    loop {
        control.check_cancelled()?;
        let event = reader
            .read_event()
            .map_err(|_| invalid("malformed VRT XML"))?;
        match event {
            Event::Eof => break,
            Event::Empty(ref start) => {
                validate_vrt_element(start)?;
                record_rect(start, source_windows.last_mut())?;
                writer
                    .write_event(event)
                    .map_err(|_| invalid("VRT staging failed"))?;
            }
            Event::DocType(_) => {
                return Err(invalid("VRT document types/entities are unsupported"));
            }
            Event::Start(mut start) => {
                validate_vrt_element(&start)?;
                let name = start.name();
                if name.as_ref().eq_ignore_ascii_case(b"SimpleSource")
                    || name.as_ref().eq_ignore_ascii_case(b"ComplexSource")
                {
                    source_windows.push(VrtSourceWindow::default());
                }
                record_rect(&start, source_windows.last_mut())?;
                if name.as_ref() == b"PixelFunctionType"
                    || name.as_ref() == b"PixelFunctionCode"
                    || name.as_ref() == b"SourceDataset"
                    || name.as_ref() == b"GDALWarpOptions"
                {
                    return Err(invalid(
                        "dynamic VRT pixel functions are not supported for immutable elevation",
                    ));
                }
                if name.as_ref().eq_ignore_ascii_case(b"SourceFilename") {
                    in_filename = true;
                    relative = false;
                    for attr in start.attributes() {
                        let attr = attr.map_err(|_| invalid("invalid VRT attribute"))?;
                        if attr.key.as_ref().eq_ignore_ascii_case(b"relativeToVRT") {
                            relative = attr.value.as_ref() == b"1";
                        }
                    }
                    start.clear_attributes();
                    start.push_attribute(("relativeToVRT", "0"));
                    // Worker-private child datasets: flushing must never touch
                    // an unrelated M1 or another terrain reader.
                    start.push_attribute(("shared", "0"));
                }
                writer
                    .write_event(Event::Start(start))
                    .map_err(|_| invalid("VRT staging failed"))?;
            }
            Event::GeneralRef(_) if in_filename => {
                return Err(invalid(
                    "VRT source filenames with split entity references are unsupported",
                ));
            }
            Event::CData(_) if in_filename => {
                return Err(invalid(
                    "CDATA VRT source filenames must be converted to ordinary XML text before preparation",
                ));
            }
            Event::Text(text) if in_filename => {
                let raw = text
                    .decode()
                    .map_err(|_| invalid("invalid VRT filename encoding"))?;
                let name = quick_xml::escape::unescape(&raw)
                    .map_err(|_| invalid("invalid VRT filename escaping"))?;
                let location = if name.starts_with("https://") {
                    TerrainLocation::Https {
                        url: name.into_owned(),
                    }
                } else if name.starts_with("/vsicurl/") {
                    TerrainLocation::Https {
                        url: name.trim_start_matches("/vsicurl/").into(),
                    }
                } else {
                    let child = Path::new(name.as_ref());
                    let child = if relative {
                        path.parent()
                            .ok_or_else(|| invalid("VRT base directory unavailable"))?
                            .join(child)
                    } else if child.is_absolute() {
                        child.into()
                    } else {
                        return Err(invalid(
                            "relative VRT children must declare relativeToVRT=1",
                        ));
                    };
                    TerrainLocation::LinkedFile {
                        path: child.to_string_lossy().into_owned(),
                    }
                };
                let mut child = request.clone();
                child.location = location;
                child.expected_revision = None;
                let child_key = format!("{key}/{child_index}");
                child_index += 1;
                if child_index > MAX_MEMBERS {
                    return Err(invalid("VRT dependency count exceeds4096"));
                }
                let child = acquire_one(&child, context, &child_key, Some(key), stack, visited)?;
                if result.members.len() + child.members.len() > MAX_MEMBERS {
                    return Err(invalid("VRT dependency count exceeds 4096"));
                }
                writer
                    .write_event(Event::Text(BytesText::new(
                        child
                            .path
                            .to_str()
                            .ok_or_else(|| invalid("VRT staging path is not UTF-8"))?,
                    )))
                    .map_err(|_| invalid("VRT staging failed"))?;
                Arc::get_mut(&mut result.members)
                    .expect("unique metadata")
                    .extend(child.members.iter().cloned());
                result.native_scratch_bytes = result
                    .native_scratch_bytes
                    .checked_add(child.native_scratch_bytes)
                    .ok_or_else(|| invalid("VRT native scratch bound overflow"))?;
                control.check_bytes(result.native_scratch_bytes)?;
                result.remotes.extend(child.remotes);
                Arc::get_mut(&mut result.locals)
                    .expect("unique file stamps")
                    .extend(child.locals.iter().cloned());
                Arc::get_mut(&mut result.metadata)
                    .expect("unique metadata charges")
                    .extend(child.metadata.iter().cloned());
            }
            Event::End(end) => {
                if end.name().as_ref().eq_ignore_ascii_case(b"SimpleSource")
                    || end.name().as_ref().eq_ignore_ascii_case(b"ComplexSource")
                {
                    source_windows
                        .pop()
                        .ok_or_else(|| invalid("invalid VRT source nesting"))?
                        .validate()?;
                }
                if end.name().as_ref().eq_ignore_ascii_case(b"SourceFilename") {
                    in_filename = false;
                }
                writer
                    .write_event(Event::End(end))
                    .map_err(|_| invalid("VRT staging failed"))?;
            }
            event => writer
                .write_event(event)
                .map_err(|_| invalid("VRT staging failed"))?,
        }
    }
    stack.pop();
    let staged = staging.join(format!(
        "vrt-{}.vrt",
        sha_bytes(&[key.as_bytes(), xml.as_slice()].concat())
    ));
    let file = File::create(&staged)
        .map_err(|_| TerrainReadError::Io("cannot stage immutable VRT descriptor".into()))?;
    write_staged_vrt(file, &writer.into_inner())?;
    // Include the VRT band buffers in addition to all ordered child blocks.
    result.native_scratch_bytes = result
        .native_scratch_bytes
        .checked_add(4 * 256 * 256 * 8)
        .ok_or_else(|| invalid("VRT native scratch bound overflow"))?;
    control.check_bytes(result.native_scratch_bytes)?;
    result.path = staged;
    result.check()?;
    Ok(result)
}

fn write_staged_vrt(mut file: impl Write, bytes: &[u8]) -> Result<()> {
    file.write_all(bytes)
        .map_err(|_| TerrainReadError::Io("cannot write staged VRT descriptor".into()))
}

/// Count serialized metadata without constructing a potentially large Vec.
pub(crate) fn encoded_size(value: &impl serde::Serialize, limit: u64) -> Result<u64> {
    struct Counter {
        count: u64,
        limit: u64,
    }
    impl Write for Counter {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.count = self
                .count
                .checked_add(bytes.len() as u64)
                .filter(|v| *v <= self.limit)
                .ok_or_else(|| std::io::Error::other("metadata limit"))?;
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut counter = Counter { count: 0, limit };
    serde_json::to_writer(&mut counter, value)
        .map_err(|_| invalid("terrain metadata exceeds its bounded size limit"))?;
    Ok(counter.count)
}

/// GDAL auxiliary files can change scale, georeferencing or masks without
/// changing the TIFF. Until explicit sidecar manifests exist, fail closed both
/// at preparation and before every publication; never silently discard a mask.
fn reject_sidecars(path: &Path) -> Result<()> {
    let mut candidates = Vec::new();
    for suffix in [".aux.xml", ".aux", ".msk", ".ovr"] {
        let mut name = path.as_os_str().to_owned();
        name.push(suffix);
        candidates.push(PathBuf::from(name));
    }
    for extension in ["tfw", "tifw", "wld", "prj", "aux", "xml"] {
        candidates.push(path.with_extension(extension));
    }
    if candidates.iter().any(|p| p != path && p.exists()) {
        return Err(invalid(
            "external raster sidecar/mask is not revision-pinned; embed its georeferencing, scale and mask in a self-contained GeoTIFF before using terrain",
        ));
    }
    Ok(())
}
fn validate_vrt_element(element: &quick_xml::events::BytesStart<'_>) -> Result<()> {
    let name = element.name();
    let lower = name.as_ref().to_ascii_lowercase();
    if lower == b"openoptions"
        || (lower.ends_with(b"source") && lower != b"simplesource" && lower != b"complexsource")
    {
        return Err(invalid(
            "terrain accepts only ordinary 1:1 SimpleSource/ComplexSource VRT mosaics; materialize resized, filtered, array or custom-open VRTs to a self-contained GeoTIFF",
        ));
    }
    if [
        b"sourcedataset".as_slice(),
        b"gdalwarpoptions",
        b"pixelfunctiontype",
        b"pixelfunctioncode",
        b"sourcefile",
        b"overview",
        b"overviewlist",
    ]
    .contains(&lower.as_slice())
    {
        return Err(invalid("unsupported dynamic/external VRT construct"));
    }
    if matches!(
        name.as_ref(),
        b"SourceDataset"
            | b"GDALWarpOptions"
            | b"PixelFunctionType"
            | b"PixelFunctionCode"
            | b"SourceFile"
            | b"Overview"
            | b"OverviewList"
    ) {
        return Err(invalid(
            "unsupported dynamic/external VRT construct; convert to a simple numeric VRT or self-contained GeoTIFF",
        ));
    }
    for attribute in element.attributes() {
        let attribute = attribute.map_err(|_| invalid("invalid VRT attribute"))?;
        if attribute.key.as_ref().eq_ignore_ascii_case(b"subClass")
            && attribute.value.as_ref() != b"VRTSourcedRasterBand"
        {
            return Err(invalid(
                "unsupported VRT subclass; only ordinary numeric source bands are immutable",
            ));
        }
    }
    Ok(())
}

#[derive(Default)]
struct VrtSourceWindow {
    source: Option<[u32; 2]>,
    destination: Option<[u32; 2]>,
}
impl VrtSourceWindow {
    fn validate(&self) -> Result<()> {
        if self.source != self.destination {
            return Err(invalid(
                "resized VRT source rectangles are unsupported; materialize the VRT to a self-contained GeoTIFF or prepare the separate source rasters as an ordered terrain mosaic",
            ));
        }
        Ok(())
    }
}
fn record_rect(
    element: &quick_xml::events::BytesStart<'_>,
    window: Option<&mut VrtSourceWindow>,
) -> Result<()> {
    let name = element.name();
    let source = name.as_ref().eq_ignore_ascii_case(b"SrcRect");
    if !source && !name.as_ref().eq_ignore_ascii_case(b"DstRect") {
        return Ok(());
    }
    let window =
        window.ok_or_else(|| invalid("VRT source rectangle is outside an ordinary source"))?;
    let mut dimensions = [None, None];
    for attribute in element.attributes() {
        let attribute = attribute.map_err(|_| invalid("invalid VRT rectangle"))?;
        let key = attribute.key.as_ref();
        if [b"xOff".as_slice(), b"yOff", b"xSize", b"ySize"]
            .iter()
            .any(|v| key.eq_ignore_ascii_case(v))
        {
            let value = std::str::from_utf8(attribute.value.as_ref())
                .ok()
                .and_then(|v| v.parse::<f64>().ok())
                .filter(|v| {
                    v.is_finite() && *v >= 0.0 && *v <= f64::from(i32::MAX) && v.fract() == 0.0
                })
                .ok_or_else(|| {
                    invalid(
                        "VRT terrain rectangles require finite nonnegative integer pixel addresses",
                    )
                })? as u32;
            if key.eq_ignore_ascii_case(b"xSize") {
                dimensions[0] = Some(value);
            }
            if key.eq_ignore_ascii_case(b"ySize") {
                dimensions[1] = Some(value);
            }
        }
    }
    let [Some(width), Some(height)] = dimensions else {
        return Err(invalid(
            "VRT terrain rectangles require explicit width and height",
        ));
    };
    if width == 0 || height == 0 {
        return Err(invalid("empty VRT source rectangle"));
    }
    let slot = if source {
        &mut window.source
    } else {
        &mut window.destination
    };
    if slot.replace([width, height]).is_some() {
        return Err(invalid("duplicate VRT source rectangle"));
    }
    Ok(())
}

/// Read exactly the declared immutable content length. The caller reserves the
/// payload first; no growing file can cause an unbounded read or allocation.
pub(crate) fn read_pinned_file(
    path: &Path,
    file: &carto_core::terrain::ManagedTerrainFile,
    control: &TerrainReadControl,
) -> Result<Vec<u8>> {
    control.check_cancelled()?;
    let length =
        usize::try_from(file.bytes).map_err(|_| invalid("managed content is not addressable"))?;
    let mut input = File::open(path).map_err(|_| invalid("managed terrain content is missing"))?;
    let mut bytes = super::filled_buffer(length, 0u8)?;
    for chunk in bytes.chunks_mut(64 * 1024) {
        control.check_cancelled()?;
        input.read_exact(chunk).map_err(|_| {
            TerrainReadError::SourceChanged("managed terrain content length changed".into())
        })?;
    }
    let mut extra = [0u8; 1];
    if input
        .read(&mut extra)
        .map_err(|_| invalid("cannot read managed terrain content"))?
        != 0
        || sha_bytes(&bytes) != file.sha256
    {
        return Err(TerrainReadError::SourceChanged(
            "managed terrain content hash/length changed".into(),
        ));
    }
    control.check_cancelled()?;
    Ok(bytes)
}

#[cfg(test)]
mod integrity_tests {
    use super::*;

    #[test]
    fn source_read_io_reports_bounded_recovery_without_raw_error_details() {
        let private = "private filesystem detail ".repeat(4096);
        let error = source_read_io(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            private,
        ));
        let TerrainReadError::Io(message) = error else {
            panic!("an operational read failure cannot prove invalid input");
        };
        assert!(message.len() < 256);
        assert!(!message.contains("private filesystem"));
        assert!(message.contains("permission denied"));
        assert!(message.contains("available and readable, then verify again"));
    }

    #[test]
    fn private_vrt_output_failures_are_io_without_invalid_dependency_evidence() {
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("source.tif");
        let dataset = gdal::DriverManager::get_driver_by_name("GTiff")
            .unwrap()
            .create_with_band_type::<f32, _>(&source, 2, 2, 1)
            .unwrap();
        drop(dataset);
        let vrt = directory.path().join("source.vrt");
        fs::write(&vrt, r#"<VRTDataset rasterXSize="2" rasterYSize="2"><VRTRasterBand dataType="Float32" band="1"><SimpleSource><SourceFilename relativeToVRT="1">source.tif</SourceFilename><SourceBand>1</SourceBand><SrcRect xOff="0" yOff="0" xSize="2" ySize="2"/><DstRect xOff="0" yOff="0" xSize="2" ySize="2"/></SimpleSource></VRTRasterBand></VRTDataset>"#).unwrap();
        let control = TerrainReadControl::new(64 * 1024 * 1024).unwrap();
        let before = [
            sha_file(&source, &control).unwrap(),
            sha_file(&vrt, &control).unwrap(),
        ];
        let request = TerrainSourceRequest::linked(vrt.to_string_lossy());
        let resolver = TerrainResolver::default();
        let staging = directory.path().join("valid-staging");
        fs::create_dir(&staging).unwrap();
        drop(acquire(&request, &resolver, &staging, true, &control).unwrap());
        // A regular file in place of the private staging directory produces a
        // deterministic create failure without changing permissions or filling disk.
        let blocked = directory.path().join("blocked-staging");
        fs::write(&blocked, b"occupied").unwrap();
        let failure = match acquire_detailed(&request, &resolver, &blocked, true, &control) {
            Ok(_) => panic!("private VRT staging unexpectedly succeeded"),
            Err(failure) => failure,
        };
        assert!(matches!(failure.error, TerrainReadError::Io(_)));
        assert!(failure.member.is_none());
        assert_eq!(control.used_bytes(), 0);
        assert_eq!(
            before,
            [
                sha_file(&source, &control).unwrap(),
                sha_file(&vrt, &control).unwrap()
            ]
        );

        struct InterruptedWrite(bool);
        impl Write for InterruptedWrite {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                if std::mem::replace(&mut self.0, true) {
                    Err(std::io::Error::other("injected private output failure"))
                } else {
                    Ok(bytes.len().min(1))
                }
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        // Exercise the same production write_all path after a successful short
        // write: a partial private descriptor is an I/O error, never bad input.
        assert!(matches!(
            write_staged_vrt(InterruptedWrite(false), b"<VRTDataset/>"),
            Err(TerrainReadError::Io(_))
        ));
    }
}
