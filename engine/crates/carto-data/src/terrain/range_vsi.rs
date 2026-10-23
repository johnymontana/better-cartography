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

pub(crate) struct RemoteObject {
    pub path: String,
    url: String,
    /// Sent as `Authorization: Bearer` with every range (#347); never in
    /// `path` or any error.
    bearer: Option<String>,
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
        Ok(Self::from_revision(url, revision, bearer, control))
    }
    pub fn rebind(&self, control: &TerrainReadControl) -> Arc<Self> {
        Self::from_revision(
            self.url.clone(),
            self.revision.clone(),
            self.bearer.clone(),
            control,
        )
    }
    fn from_revision(
        url: String,
        revision: SourceRevision,
        bearer: Option<String>,
        control: &TerrainReadControl,
    ) -> Arc<Self> {
        let object = Arc::new(Self {
            path: format!("{PREFIX}{}.tif", NEXT.fetch_add(1, Ordering::Relaxed)),
            url,
            bearer,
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
        let payload = http::fetch_with(
            &self.url,
            Some((offset, length)),
            Some(etag),
            self.bearer.as_deref(),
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
        Ok(Self::from_revision(url, revision, bearer, control))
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
        #[cfg(target_os = "macos")]
        let native = buffer.cast::<libc::stat>();
        #[cfg(not(target_os = "macos"))]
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
