use std::ffi::{CStr, CString};

use super::{Result, invalid};

/// Restores the exact prior thread-local setting; never mutates other readers.
pub(crate) struct ThreadOption {
    key: CString,
    previous: Option<CString>,
}
impl ThreadOption {
    pub fn set(key: &str, value: &str) -> Result<Self> {
        let key = CString::new(key).map_err(|_| invalid("invalid GDAL option name"))?;
        let value = CString::new(value).map_err(|_| invalid("invalid GDAL option value"))?;
        // SAFETY: option strings live for this synchronous call. A null default
        // distinguishes absent TLS override from a global/default value.
        let old =
            unsafe { gdal_sys::CPLGetThreadLocalConfigOption(key.as_ptr(), std::ptr::null()) };
        let previous = if old.is_null() {
            None
        } else {
            Some(unsafe { CStr::from_ptr(old) }.to_owned())
        };
        unsafe { gdal_sys::CPLSetThreadLocalConfigOption(key.as_ptr(), value.as_ptr()) };
        Ok(Self { key, previous })
    }
}
impl Drop for ThreadOption {
    fn drop(&mut self) {
        unsafe {
            gdal_sys::CPLSetThreadLocalConfigOption(
                self.key.as_ptr(),
                self.previous
                    .as_ref()
                    .map_or(std::ptr::null(), |s| s.as_ptr()),
            );
        }
    }
}

/// Native diagnostics can contain signed URLs or nested VRT filenames. Suppress
/// their automatic printing; callers return contextual, credential-free errors.
pub(crate) struct QuietErrors;
impl QuietErrors {
    pub fn new() -> Self {
        unsafe { gdal_sys::CPLPushErrorHandler(Some(gdal_sys::CPLQuietErrorHandler)) };
        Self
    }
}
impl Drop for QuietErrors {
    fn drop(&mut self) {
        unsafe { gdal_sys::CPLPopErrorHandler() };
    }
}
