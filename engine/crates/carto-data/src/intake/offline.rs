//! Per-worker local driver policy. GDAL's HTTP hook and option overrides are
//! thread-local. The process's catalog and terrain workers retain their settings.
use super::problem;
use crate::DataError;
use std::{
    ffi::{CStr, CString},
    marker::PhantomData,
    rc::Rc,
};

unsafe extern "C" {
    fn carto_intake_push_offline() -> std::ffi::c_int;
    fn CPLHTTPPopFetchCallback() -> std::ffi::c_int;
}

pub(super) struct Offline {
    original: Vec<(CString, Option<CString>)>,
    _thread: PhantomData<Rc<()>>,
}
impl Offline {
    pub(super) fn enter() -> Result<Self, DataError> {
        // Only this thread's GDAL fetch callback stack is modified.
        if unsafe { carto_intake_push_offline() } == 0 {
            return Err(problem("Could not admit the local-only GDAL reader"));
        }
        let mut guard = Self {
            original: Vec::new(),
            _thread: PhantomData,
        };
        for (key, value) in [
            ("GDAL_PAM_ENABLED", "YES"),
            ("GDAL_DISABLE_READDIR_ON_OPEN", "TRUE"),
            ("CPL_VSIL_CURL_ALLOWED_FILENAME", "/carto-no-remote-intake"),
            (
                "CPL_VSIL_CURL_ALLOWED_EXTENSIONS",
                ".carto-no-remote-intake",
            ),
            ("OGR_SQLITE_ALLOW_EXTERNAL_ACCESS", "NO"),
            ("OGR_SQLITE_LOAD_EXTENSIONS", ""),
            ("OGR_GEOJSON_MAX_OBJ_SIZE", "32"),
            ("GDAL_NUM_THREADS", "1"),
        ] {
            let key = CString::new(key).expect("static key");
            let value = CString::new(value).expect("static value");
            // GDAL copies these strings. A null old pointer indicates no
            // thread override, which must be restored as such on exit.
            let old =
                unsafe { gdal_sys::CPLGetThreadLocalConfigOption(key.as_ptr(), std::ptr::null()) };
            let original = (!old.is_null()).then(|| unsafe { CStr::from_ptr(old) }.to_owned());
            unsafe { gdal_sys::CPLSetThreadLocalConfigOption(key.as_ptr(), value.as_ptr()) };
            guard.original.push((key, original));
        }
        Ok(guard)
    }
}
impl Drop for Offline {
    fn drop(&mut self) {
        for (key, old) in self.original.iter().rev() {
            unsafe {
                gdal_sys::CPLSetThreadLocalConfigOption(
                    key.as_ptr(),
                    old.as_ref().map_or(std::ptr::null(), |v| v.as_ptr()),
                )
            };
        }
        unsafe { CPLHTTPPopFetchCallback() };
    }
}
