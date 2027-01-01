//! Revision-scoped read-only VSI files. Remote bytes never enter GDAL's global
//! URL-only VSICURL cache; leases outlive every native callback using them.
use std::collections::{HashMap, VecDeque};
use std::ffi::{CStr, c_char, c_int, c_void};
use std::sync::{
    Arc, LazyLock, Mutex, OnceLock, PoisonError, Weak,
    atomic::{AtomicU64, Ordering},
};

use carto_core::terrain::SourceRevision;
use carto_terrain::{TerrainReadControl, TerrainReadError};

use super::{Result, http, invalid};

const PREFIX: &str = "/vsicarto_terrain/";
static NEXT: AtomicU64 = AtomicU64::new(1);
static OBJECTS: LazyLock<Mutex<HashMap<String, Weak<RemoteObject>>>> =
    LazyLock::new(Mutex::default);

#[derive(Clone)]
enum Origin {
    /// Credentials never enter a VSI path or a diagnostic.
    Http { url: String, bearer: Option<String> },
    /// No URL or network fallback. Only the acquisition worker can supply bytes.
    Acquisition(Arc<dyn Fn(u64, usize) -> Result<Vec<u8>> + Send + Sync>),
}

pub(crate) struct RemoteObject {
    pub path: String,
    origin: Origin,
    /// Bytes of every range fetched for this object (#347's byte count).
    fetched: AtomicU64,
    pub revision: SourceRevision,
    control: TerrainReadControl,
    cache: Mutex<VecDeque<(u64, Arc<http::Payload>)>>,
    error: Mutex<Option<TerrainReadError>>,
}
impl RemoteObject {
    pub fn pin(
        url: String,
        expected: Option<&SourceRevision>,
        control: &TerrainReadControl,
    ) -> Result<Arc<Self>> {
        Self::pin_with(url, expected, None, control)
    }
    /// [`pin`](Self::pin) whose ranges carry `bearer` (#347).
    pub fn pin_with(
        url: String,
        expected: Option<&SourceRevision>,
        bearer: Option<String>,
        control: &TerrainReadControl,
    ) -> Result<Arc<Self>> {
        install()?;
        let revision = http::probe_with(&url, bearer.as_deref(), control)?;
        if expected.is_some_and(|v| v != &revision) {
            return Err(TerrainReadError::SourceChanged(
                "remote source does not match its recorded revision".into(),
            ));
        }
        Ok(Self::from_revision(
            Origin::Http { url, bearer },
            revision,
            control,
        ))
    }
    pub fn rebind(&self, control: &TerrainReadControl) -> Arc<Self> {
        Self::from_revision(self.origin.clone(), self.revision.clone(), control)
    }
    fn from_revision(
        origin: Origin,
        revision: SourceRevision,
        control: &TerrainReadControl,
    ) -> Arc<Self> {
        let object = Arc::new(Self {
            path: format!("{PREFIX}{}.tif", NEXT.fetch_add(1, Ordering::Relaxed)),
            origin,
            fetched: AtomicU64::new(0),
            revision,
            control: control.clone(),
            cache: Mutex::default(),
            error: Mutex::default(),
        });
        OBJECTS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(object.path.clone(), Arc::downgrade(&object));
        object
    }
    pub fn clear_cache(&self) {
        self.cache
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        let mut error = self.error.lock().unwrap_or_else(PoisonError::into_inner);
        if matches!(*error, Some(TerrainReadError::BudgetExceeded { .. })) {
            *error = None;
        }
    }
    pub fn length(&self) -> u64 {
        match &self.revision {
            SourceRevision::Remote { content_length, .. } => *content_length,
            _ => 0,
        }
    }
    pub fn check(&self) -> Result<()> {
        self.control.check_cancelled()?;
        if let Some(error) = self
            .error
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
        {
            return Err(error.clone());
        }
        Ok(())
    }
    fn block(&self, offset: u64) -> Result<Arc<http::Payload>> {
        self.check()?;
        let mut cache = self.cache.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(i) = cache.iter().position(|(o, _)| *o == offset) {
            let item = cache.remove(i).expect("known cached range");
            let result = item.1.clone();
            cache.push_front(item);
            return Ok(result);
        }
        // Retained payload plus transport metadata uses at most 1/8 of the job
        // cap, with a minimum single range. Evict before the next transfer.
        let max_blocks =
            (self.control.max_bytes() / 8 / (http::RANGE_BYTES as u64 + http::METADATA_BYTES))
                .clamp(1, 32) as usize;
        while cache.len() >= max_blocks {
            cache.pop_back();
        }
        let length = (self.length() - offset).min(http::RANGE_BYTES as u64) as usize;
        while !cache.is_empty()
            && self
                .control
                .check_bytes(length as u64 + http::METADATA_BYTES)
                .is_err()
        {
            cache.pop_back();
        }
        drop(cache);
        let SourceRevision::Remote {
            etag,
            content_length,
            ..
        } = &self.revision
        else {
            unreachable!()
        };
        let payload = match &self.origin {
            Origin::Acquisition(read) => {
                let reservation = self
                    .control
                    .reserve_bytes(length as u64 + http::METADATA_BYTES)?;
                let bytes = read(offset, length)?;
                if bytes.len() != length {
                    return Err(invalid("incomplete acquisition range"));
                }
                http::Payload::validated(bytes, reservation)
            }
            Origin::Http { url, bearer } => {
                let payload = http::fetch_with(
                    url,
                    Some((offset, length)),
                    Some(etag),
                    bearer.as_deref(),
                    length,
                    &self.control,
                )?;
                if payload.missing.is_some() {
                    return Err(TerrainReadError::SourceChanged(
                        "pinned remote object is now missing".into(),
                    ));
                }
                let total = http::content_range(&payload, offset, length)?;
                if total != *content_length || payload.header("etag")? != Some(etag.as_str()) {
                    return Err(TerrainReadError::SourceChanged(
                        "remote range validator or length changed; refresh the source".into(),
                    ));
                }
                payload
            }
        };
        self.fetched
            .fetch_add(payload.bytes.len() as u64, Ordering::Relaxed);
        let payload = Arc::new(payload);
        self.cache
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push_front((offset, payload.clone()));
        Ok(payload)
    }
    /// Bytes fetched so far, every range counted once per transfer.
    pub fn fetched_bytes(&self) -> u64 {
        self.fetched.load(Ordering::Relaxed)
    }
    /// Pin an object whose revision was already probed (a HEAD): no request.
    pub fn from_probed(
        url: String,
        revision: SourceRevision,
        bearer: Option<String>,
        control: &TerrainReadControl,
    ) -> Result<Arc<Self>> {
        install()?;
        if let SourceRevision::Remote { etag, .. } = &revision {
            http::validate_etag(etag)?;
        } else {
            return Err(invalid("a remote object needs a remote revision"));
        }
        Ok(Self::from_revision(
            Origin::Http { url, bearer },
            revision,
            control,
        ))
    }
    /// Read `[offset, offset + out.len())` through the range cache.
    pub fn read_at(&self, offset: u64, out: &mut [u8]) -> Result<usize> {
        self.read(offset, out)
    }
    fn read(&self, offset: u64, out: &mut [u8]) -> Result<usize> {
        self.check()?;
        let count = (self.length().saturating_sub(offset)).min(out.len() as u64) as usize;
        let mut copied = 0;
        while copied < count {
            self.control.check_cancelled()?;
            let pos = offset + copied as u64;
            let block_start = pos / http::RANGE_BYTES as u64 * http::RANGE_BYTES as u64;
            let block = self.block(block_start)?;
            let within = (pos - block_start) as usize;
            let n = (count - copied).min(block.bytes.len().saturating_sub(within));
            if n == 0 {
                return Err(invalid("pinned range did not cover requested bytes"));
            }
            out[copied..copied + n].copy_from_slice(&block.bytes[within..within + n]);
            copied += n;
        }
        Ok(copied)
    }
    fn record_error(&self, error: TerrainReadError) {
        let mut slot = self.error.lock().unwrap_or_else(PoisonError::into_inner);
        if slot.is_none() {
            *slot = Some(error);
        }
    }
}
impl Drop for RemoteObject {
    fn drop(&mut self) {
        OBJECTS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&self.path);
    }
}
struct Handle {
    object: Arc<RemoteObject>,
    position: u64,
    eof: bool,
    error: bool,
}
unsafe fn lookup(filename: *const c_char) -> Option<Arc<RemoteObject>> {
    if filename.is_null() {
        return None;
    }
    let filename = unsafe { CStr::from_ptr(filename) }.to_str().ok()?;
    OBJECTS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(&format!("{PREFIX}{filename}"))?
        .upgrade()
}
fn boundary<T: Copy>(failure: T, f: impl FnOnce() -> T) -> T {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).unwrap_or(failure)
}
unsafe extern "C" fn open(
    _: *mut c_void,
    filename: *const c_char,
    access: *const c_char,
) -> *mut c_void {
    boundary(std::ptr::null_mut(), || {
        if access.is_null() || !matches!(unsafe { CStr::from_ptr(access) }.to_bytes(), b"r" | b"rb")
        {
            return std::ptr::null_mut();
        }
        let Some(object) = (unsafe { lookup(filename) }) else {
            return std::ptr::null_mut();
        };
        if object.check().is_err() {
            return std::ptr::null_mut();
        }
        Box::into_raw(Box::new(Handle {
            object,
            position: 0,
            eof: false,
            error: false,
        }))
        .cast()
    })
}
unsafe extern "C" fn close(file: *mut c_void) -> c_int {
    boundary(-1, || {
        if !file.is_null() {
            drop(unsafe { Box::from_raw(file.cast::<Handle>()) });
        }
        0
    })
}
unsafe extern "C" fn tell(file: *mut c_void) -> u64 {
    if file.is_null() {
        0
    } else {
        unsafe { &*file.cast::<Handle>() }.position
    }
}
unsafe extern "C" fn seek(file: *mut c_void, offset: u64, whence: c_int) -> c_int {
    boundary(-1, || {
        if file.is_null() {
            return -1;
        }
        let h = unsafe { &mut *file.cast::<Handle>() };
        let next = match whence {
            0 => Some(offset),
            1 => h.position.checked_add_signed(offset as i64),
            2 => h.object.length().checked_add_signed(offset as i64),
            _ => None,
        };
        let Some(next) = next else {
            h.error = true;
            return -1;
        };
        h.position = next;
        h.eof = false;
        0
    })
}
unsafe extern "C" fn read(
    file: *mut c_void,
    buffer: *mut c_void,
    size: usize,
    count: usize,
) -> usize {
    boundary(0, || {
        if file.is_null() || buffer.is_null() || size == 0 {
            return 0;
        }
        let h = unsafe { &mut *file.cast::<Handle>() };
        let Some(length) = size.checked_mul(count) else {
            h.error = true;
            return 0;
        };
        if length > isize::MAX as usize {
            h.error = true;
            return 0;
        }
        let out = unsafe { std::slice::from_raw_parts_mut(buffer.cast::<u8>(), length) };
        match h.object.read(h.position, out) {
            Ok(n) => {
                h.position += n as u64;
                h.eof = n < length;
                n / size
            }
            Err(e) => {
                h.object.record_error(e);
                h.error = true;
                0
            }
        }
    })
}
unsafe extern "C" fn eof(file: *mut c_void) -> c_int {
    i32::from(!file.is_null() && unsafe { &*file.cast::<Handle>() }.eof)
}
unsafe extern "C" fn error(file: *mut c_void) -> c_int {
    i32::from(file.is_null() || unsafe { &*file.cast::<Handle>() }.error)
}
unsafe extern "C" fn clear_error(file: *mut c_void) {
    if !file.is_null() {
        let h = unsafe { &mut *file.cast::<Handle>() };
        h.error = false;
        h.eof = false;
    }
}
unsafe extern "C" fn stat(
    _: *mut c_void,
    filename: *const c_char,
    buffer: *mut gdal_sys::VSIStatBufL,
    _: c_int,
) -> c_int {
    boundary(-1, || {
        if buffer.is_null() {
            return -1;
        }
        let Some(object) = (unsafe { lookup(filename) }) else {
            return -1;
        };
        let Ok(size) = i64::try_from(object.length()) else {
            return -1;
        };
        // GDAL's generated stat64 is opaque; libc owns the native platform ABI.
        // Every Apple platform (macOS, iOS and its simulator) has one 64-bit
        // `struct stat` and no `stat64` type.
        #[cfg(target_vendor = "apple")]
        let native = buffer.cast::<libc::stat>();
        #[cfg(not(target_vendor = "apple"))]
        let native = buffer.cast::<libc::stat64>();
        unsafe {
            std::ptr::write_bytes(native, 0, 1);
            (*native).st_mode = (libc::S_IFREG | 0o444) as _;
            (*native).st_size = size as _;
        }
        0
    })
}
unsafe extern "C" fn siblings(_: *mut c_void, _: *const c_char) -> *mut *mut c_char {
    // Empty owned string-list prevents speculative .aux.xml / directory probes.
    unsafe { gdal_sys::CPLCalloc(1, std::mem::size_of::<*mut c_char>()).cast() }
}
fn install() -> Result<()> {
    static INSTALLED: OnceLock<bool> = OnceLock::new();
    let ok = *INSTALLED.get_or_init(|| unsafe {
        let callbacks = gdal_sys::VSIAllocFilesystemPluginCallbacksStruct();
        if callbacks.is_null() {
            return false;
        }
        (*callbacks).open = Some(open);
        (*callbacks).close = Some(close);
        (*callbacks).tell = Some(tell);
        (*callbacks).seek = Some(seek);
        (*callbacks).read = Some(read);
        (*callbacks).eof = Some(eof);
        (*callbacks).error = Some(error);
        (*callbacks).clear_err = Some(clear_error);
        (*callbacks).stat = Some(stat);
        (*callbacks).sibling_files = Some(siblings);
        (*callbacks).nBufferSize = 0;
        (*callbacks).nCacheSize = 0;
        let result = gdal_sys::VSIInstallPluginHandler(c"/vsicarto_terrain/".as_ptr(), callbacks);
        gdal_sys::VSIFreeFilesystemPluginCallbacksStruct(callbacks);
        result == 0
    });
    if ok {
        Ok(())
    } else {
        Err(invalid(
            "could not initialize revision-pinned terrain file handler",
        ))
    }
}

/// A synchronous native read can happen on any GDAL thread. Only offsets
/// cross to the caller, which retains its borrowed job, credentials and
/// ledger. Every read waits for its reply. Dropping the receiver unblocks
/// all outstanding reads, including on an error or panic in the caller.
struct RangeRequest {
    offset: u64,
    length: usize,
    reply: std::sync::mpsc::SyncSender<Vec<u8>>,
}

struct EndReads(std::sync::mpsc::Sender<Option<RangeRequest>>);

impl Drop for EndReads {
    fn drop(&mut self) {
        // Do not rely on GDAL releasing every native file handle to signal EOF.
        let _ = self.0.send(None);
    }
}

impl super::RemoteCog {
    /// Read a pinned COG through the caller's bounded acquisition transport.
    /// The caller must validate the ETag, length and exact interval before
    /// returning bytes, even for a restored block. Only the native reader
    /// moves to a scoped worker. The fetch closure runs on this thread.
    pub fn with_range_reader<T, E>(
        etag: &str,
        length: u64,
        control: &TerrainReadControl,
        mut fetch: impl FnMut(u64, usize) -> std::result::Result<Vec<u8>, E>,
        window: impl FnOnce(&Self) -> std::result::Result<T, E> + Send,
    ) -> std::result::Result<T, E>
    where
        T: Send,
        E: From<TerrainReadError> + Send,
    {
        http::validate_etag(etag)?;
        if length == 0 {
            return Err(invalid("empty cloud-optimized GeoTIFF").into());
        }
        install()?;
        std::thread::scope(|scope| {
            let (tx, rx) = std::sync::mpsc::channel();
            let finish = EndReads(tx.clone());
            let worker = std::thread::Builder::new()
                .spawn_scoped(scope, move || {
                    let _finish = finish;
                    let origin = Origin::Acquisition(Arc::new(move |offset, length| {
                        let (reply, response) = std::sync::mpsc::sync_channel(0);
                        tx.send(Some(RangeRequest {
                            offset,
                            length,
                            reply,
                        }))
                        .map_err(|_| TerrainReadError::Cancelled)?;
                        response.recv().map_err(|_| TerrainReadError::Cancelled)
                    }));
                    let revision = SourceRevision::Remote {
                        etag: etag.to_string(),
                        content_length: length,
                        last_modified: None,
                    };
                    let object = RemoteObject::from_revision(origin, revision.clone(), control);
                    let cog = Self {
                        vsi_path: object.path.clone(),
                        revision,
                        object,
                    };
                    let value = window(&cog);
                    cog.check()?;
                    value
                })
                .map_err(|_| invalid("could not start a COG window reader"))?;
            while let Ok(Some(request)) = rx.recv() {
                control.check_cancelled()?;
                let bytes = fetch(request.offset, request.length)?;
                request
                    .reply
                    .send(bytes)
                    .map_err(|_| TerrainReadError::Cancelled)?;
            }
            worker
                .join()
                .map_err(|_| invalid("COG window reader failed"))?
        })
    }
}

#[cfg(test)]
mod acquisition_tests {
    use super::*;
    use crate::terrain::RemoteCog;

    #[test]
    fn caller_supplies_only_the_window_across_native_threads() {
        let control = TerrainReadControl::new(32 << 20).unwrap();
        let owner = std::thread::current().id();
        let mut calls = Vec::new();
        let block = http::RANGE_BYTES as u64;
        let length = 15 * block + 17;
        RemoteCog::with_range_reader(
            "\"a\"",
            length,
            &control,
            |start, size| {
                assert_eq!(owner, std::thread::current().id());
                calls.push((start, size));
                Ok(vec![(start / block) as u8; size])
            },
            |cog| -> Result<()> {
                let mut pair = [0u8; 2];
                let at = 15 * block - 1;
                // A window straddles two blocks at the end of a large object.
                assert_eq!(cog.object.read_at(at, &mut pair)?, 2);
                assert_eq!(pair, [14, 15]);
                let clone = cog.object.clone();
                std::thread::spawn(move || clone.read_at(at, &mut [0; 2]))
                    .join()
                    .unwrap()?;
                assert_eq!(cog.bytes_read(), block + 17);
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(calls, [(14 * block, http::RANGE_BYTES), (15 * block, 17)]);
        assert_eq!(control.used_bytes(), 0);
    }

    #[test]
    fn an_invalid_or_failed_range_cannot_reach_the_native_reader() {
        let control = TerrainReadControl::new(8 << 20).unwrap();
        let read = |cog: &RemoteCog| cog.object.read_at(0, &mut [0; 1]);
        let short = RemoteCog::with_range_reader("\"a\"", 2, &control, |_, _| Ok(vec![0]), read);
        assert!(short.is_err());
        let failed = RemoteCog::with_range_reader(
            "\"a\"",
            2,
            &control,
            |_, _| Err(TerrainReadError::Io("ledger full".into())),
            read,
        );
        assert!(matches!(failed, Err(TerrainReadError::Io(message)) if message == "ledger full"));
        let mut unexpected = |_, _| -> Result<Vec<u8>> { panic!("fetch before validation") };
        assert!(
            RemoteCog::with_range_reader("W/\"a\"", 2, &control, &mut unexpected, read).is_err()
        );
        let tiny = TerrainReadControl::new(1).unwrap();
        assert!(matches!(
            RemoteCog::with_range_reader("\"a\"", 2, &tiny, &mut unexpected, read),
            Err(TerrainReadError::BudgetExceeded { .. })
        ));
        control.cancel();
        assert!(matches!(
            RemoteCog::with_range_reader("\"a\"", 2, &control, unexpected, read),
            Err(TerrainReadError::Cancelled)
        ));
        assert_eq!(control.used_bytes(), 0);
    }
}
