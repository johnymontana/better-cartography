//! Bounded, conditional transport on GDAL's existing libcurl stack. Never uses
//! VSICURL's URL-only byte cache. Ambiguous HTTP metadata fails closed.
//! The narrow native adapter adds cancellable unknown-length transfers to the
//! same libcurl stack used by GDAL. A 200 carrying the exact requested interval,
//! length and validator remains equivalent to 206; empty 2xx and unqualified
//! whole-file responses are rejected.
use std::collections::BTreeMap;
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::sync::atomic::Ordering;

use carto_core::terrain::SourceRevision;
use carto_terrain::{TerrainMemoryReservation, TerrainReadControl, TerrainReadError};

use super::util::{QuietErrors, ThreadOption};
use super::{Result, invalid};

pub(crate) const RANGE_BYTES: usize = 256 * 1024;
pub(crate) const MAX_PAYLOAD: usize = 16 * 1024 * 1024;
// Covers the bounded URL/request copies, simultaneous C/Rust response headers,
// and per-field bookkeeping. Retain this charge with each cached payload. The
// process-wide native/TLS baseline is outside the per-job allocation ledger.
pub(crate) const METADATA_BYTES: u64 = 512 * 1024;

// Public cpl_http.h layout, also used by the existing vector tile client.
#[repr(C)]
struct HttpResult {
    status: c_int,
    content_type: *mut c_char,
    error: *mut c_char,
    data_len: c_int,
    data_alloc: c_int,
    data: *mut u8,
    headers: *mut *mut c_char,
    mime_count: c_int,
    mime_parts: *mut c_void,
}
#[cfg(not(carto_no_http_transport))]
unsafe extern "C" {
    fn carto_terrain_http_fetch(
        url: *const c_char,
        headers: *const c_char,
        progress: Option<unsafe extern "C" fn(f64, *const c_char, *mut c_void) -> c_int>,
        progress_arg: *mut c_void,
        write: Option<unsafe extern "C" fn(*mut c_void, usize, usize, *mut c_void) -> usize>,
        write_arg: *mut c_void,
        http_status: *mut std::ffi::c_long,
    ) -> *mut HttpResult;
}
unsafe extern "C" {
    fn CPLHTTPDestroyResult(result: *mut HttpResult);
}
/// SPIKE(ios): stands in for the libcurl shim's `carto_terrain_http_fetch` in
/// a build without it (`carto_no_http_transport`; see
/// `crate::http::transport_available`). It sends nothing and returns NULL;
/// [`fetch_with`] refuses before it gets here. Production needs a real
/// transport behind this signature (a host `URLSession` callback, or a static
/// libcurl with a TLS backend).
#[cfg(carto_no_http_transport)]
unsafe fn carto_terrain_http_fetch(
    _url: *const c_char,
    _headers: *const c_char,
    _progress: Option<unsafe extern "C" fn(f64, *const c_char, *mut c_void) -> c_int>,
    _progress_arg: *mut c_void,
    _write: Option<unsafe extern "C" fn(*mut c_void, usize, usize, *mut c_void) -> usize>,
    _write_arg: *mut c_void,
    _http_status: *mut std::ffi::c_long,
) -> *mut HttpResult {
    std::ptr::null_mut()
}
struct Response(*mut HttpResult);
impl Drop for Response {
    fn drop(&mut self) {
        unsafe { CPLHTTPDestroyResult(self.0) };
    }
}

pub(crate) struct Payload {
    pub bytes: Vec<u8>,
    pub headers: BTreeMap<String, Vec<String>>,
    pub missing: Option<u16>,
    _reservation: TerrainMemoryReservation,
}
impl Payload {
    /// A range already validated by the acquisition client or its checkpoint.
    pub(super) fn validated(bytes: Vec<u8>, reservation: TerrainMemoryReservation) -> Self {
        Self {
            bytes,
            headers: BTreeMap::new(),
            missing: None,
            _reservation: reservation,
        }
    }

    pub fn header(&self, name: &str) -> Result<Option<&str>> {
        match self.headers.get(name) {
            None => Ok(None),
            Some(values) if values.len() == 1 => Ok(Some(values[0].trim())),
            Some(_) => Err(invalid(format!(
                "ambiguous HTTP {name} header; use an immutable acquired copy"
            ))),
        }
    }
}
struct WriteContext<'a> {
    bytes: Vec<u8>,
    limit: usize,
    exceeded: bool,
    control: &'a TerrainReadControl,
}
unsafe extern "C" fn progress(_: f64, _: *const c_char, user: *mut c_void) -> c_int {
    if user.is_null() {
        return 0;
    }
    let c = unsafe { &*(user.cast::<TerrainReadControl>()) };
    i32::from(!c.cancellation_token().load(Ordering::Acquire))
}
unsafe extern "C" fn write(
    buffer: *mut c_void,
    size: usize,
    count: usize,
    user: *mut c_void,
) -> usize {
    if user.is_null() || buffer.is_null() {
        return 0;
    }
    // SAFETY: fetch is synchronous and retains exclusive access to this context.
    let context = unsafe { &mut *user.cast::<WriteContext<'_>>() };
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let Some(len) = size.checked_mul(count) else {
            context.exceeded = true;
            return 0;
        };
        if context.control.check_cancelled().is_err() {
            return 0;
        }
        if len > context.limit.saturating_sub(context.bytes.len()) {
            context.exceeded = true;
            return 0;
        }
        context
            .bytes
            .extend_from_slice(unsafe { std::slice::from_raw_parts(buffer.cast::<u8>(), len) });
        len
    }));
    result.unwrap_or(0)
}

pub(crate) fn fetch(
    url: &str,
    range: Option<(u64, usize)>,
    validator: Option<&str>,
    limit: usize,
    control: &TerrainReadControl,
) -> Result<Payload> {
    fetch_with(url, range, validator, None, limit, control)
}

/// [`fetch`] with an optional `Authorization: Bearer` header (#347: a STAC
/// asset whose host wants the plan's credential). The token goes in that
/// header only; no diagnostic names it.
pub(crate) fn fetch_with(
    url: &str,
    range: Option<(u64, usize)>,
    validator: Option<&str>,
    bearer: Option<&str>,
    limit: usize,
    control: &TerrainReadControl,
) -> Result<Payload> {
    control.check_cancelled()?;
    if crate::http::network_denied() {
        return Err(invalid(crate::http::NETWORK_DENIED));
    }
    if !crate::http::transport_available() {
        return Err(TerrainReadError::Io(
            crate::http::TRANSPORT_UNAVAILABLE.into(),
        ));
    }
    if limit == 0 || limit > MAX_PAYLOAD {
        return Err(invalid(
            "HTTP terrain request exceeds its bounded payload limit",
        ));
    }
    if url.len() > 64 * 1024 {
        return Err(invalid(
            "resolved terrain URL exceeds its bounded metadata limit",
        ));
    }
    let reservation = control.reserve_bytes(limit as u64 + METADATA_BYTES)?;
    let parsed = url::Url::parse(url).map_err(|_| invalid("invalid resolved terrain URL"))?;
    if !matches!(parsed.scheme(), "http" | "https")
        || !parsed.username().is_empty()
        || parsed.password().is_some()
    {
        return Err(invalid(
            "terrain resolver must return an HTTP(S) URL without embedded user information",
        ));
    }
    let url = CString::new(url).map_err(|_| invalid("terrain URL contains NUL"))?;
    let mut context = WriteContext {
        bytes: super::buffer(limit)?,
        limit,
        exceeded: false,
        control,
    };
    let mut headers = String::from("Accept-Encoding: identity\r\nCache-Control: no-cache\r\n");
    if let Some((offset, length)) = range {
        let end = offset
            .checked_add(length as u64)
            .and_then(|v| v.checked_sub(1))
            .ok_or_else(|| invalid("invalid HTTP byte range"))?;
        headers.push_str(&format!("Range: bytes={offset}-{end}\r\n"));
    }
    if let Some(value) = validator {
        validate_etag(value)?;
        headers.push_str(&format!("If-Match: {value}\r\n"));
    }
    if let Some(token) = bearer {
        if token.is_empty() || token.contains(['\r', '\n', '\0']) || token.len() > 8192 {
            return Err(invalid("the credential cannot be sent as a header"));
        }
        headers.push_str(&format!("Authorization: Bearer {token}\r\n"));
    }
    let headers = CString::new(headers).map_err(|_| invalid("invalid HTTP request headers"))?;
    let mut http_status = 0;
    let _gzip = ThreadOption::set("CPL_CURL_GZIP", "NO")?;
    let _debug = ThreadOption::set("CPL_DEBUG", "OFF")?;
    let _quiet = QuietErrors::new();
    let raw = unsafe {
        carto_terrain_http_fetch(
            url.as_ptr(),
            headers.as_ptr(),
            Some(progress),
            (control as *const TerrainReadControl).cast_mut().cast(),
            Some(write),
            (&mut context as *mut WriteContext<'_>).cast(),
            &mut http_status,
        )
    };
    if raw.is_null() {
        return Err(TerrainReadError::Io(
            "GDAL HTTP transport unavailable".into(),
        ));
    }
    let response = Response(raw);
    let result = unsafe { &*response.0 };
    control.check_cancelled()?;
    if context.exceeded {
        return Err(invalid(
            "HTTP terrain response exceeded the requested byte budget",
        ));
    }
    let error = if result.error.is_null() {
        String::new()
    } else {
        unsafe { CStr::from_ptr(result.error) }
            .to_string_lossy()
            .into_owned()
    };
    // GDAL's own exact diagnostic format is used only to classify failure;
    // success is independently validated from ranges/validators/byte counts.
    let status = error
        .strip_prefix("HTTP error code : ")
        .and_then(|s| s.parse::<u16>().ok());
    if status == Some(412) && http_status == 412 {
        return Err(TerrainReadError::SourceChanged(
            "remote validator no longer matches; refresh the source".into(),
        ));
    }
    let missing = match status {
        Some(404) if result.status == 0 && http_status == 404 => Some(404),
        _ => None,
    };
    if missing.is_none()
        && (result.status != 0 || !error.is_empty() || !(200..300).contains(&http_status))
    {
        return Err(TerrainReadError::Io(format!(
            "terrain HTTP request failed{}",
            status.map_or(String::new(), |s| format!(" (HTTP {s})"))
        )));
    }
    let mut parsed_headers = BTreeMap::<String, Vec<String>>::new();
    let mut header_bytes = 0usize;
    if !result.headers.is_null() {
        for i in 0..1024 {
            let p = unsafe { *result.headers.add(i) };
            if p.is_null() {
                break;
            }
            let line = unsafe { CStr::from_ptr(p) }.to_string_lossy();
            header_bytes = header_bytes.saturating_add(line.len());
            if header_bytes > 64 * 1024 || i == 1023 {
                return Err(invalid("terrain HTTP response has too many headers"));
            }
            if let Some((key, value)) = line.split_once('=') {
                parsed_headers
                    .entry(key.trim().to_ascii_lowercase())
                    .or_default()
                    .push(value.trim().to_owned());
            }
        }
    }
    let result = Payload {
        bytes: context.bytes,
        headers: parsed_headers,
        missing,
        _reservation: reservation,
    };
    if result
        .header("content-encoding")?
        .is_some_and(|s| !s.eq_ignore_ascii_case("identity"))
    {
        return Err(invalid(
            "encoded HTTP terrain ranges are unsupported; use an identity-encoded source",
        ));
    }
    Ok(result)
}

pub(crate) fn validate_etag(value: &str) -> Result<()> {
    if value.starts_with("W/")
        || value.len() < 2
        || !value.starts_with('"')
        || !value.ends_with('"')
        || value.len() > 2048
        || value.as_bytes()[1..value.len() - 1]
            .iter()
            .any(|&c| !(c == 0x21 || (0x23..=0x7e).contains(&c) || c >= 0x80))
    {
        return Err(invalid(
            "remote terrain needs a strong quoted ETag; acquire a complete immutable copy instead",
        ));
    }
    Ok(())
}

pub(crate) fn content_range(payload: &Payload, offset: u64, length: usize) -> Result<u64> {
    let value = payload
        .header("content-range")?
        .ok_or_else(|| invalid("server did not honor a bounded byte range; acquire a local COG"))?;
    let (span, total) = value
        .strip_prefix("bytes ")
        .and_then(|v| v.split_once('/'))
        .ok_or_else(|| invalid("invalid terrain Content-Range"))?;
    let (start, end) = span
        .split_once('-')
        .ok_or_else(|| invalid("invalid terrain Content-Range span"))?;
    let numbers = (
        start.parse::<u64>(),
        end.parse::<u64>(),
        total.parse::<u64>(),
    );
    let (Ok(start), Ok(end), Ok(total)) = numbers else {
        return Err(invalid("invalid terrain Content-Range numbers"));
    };
    if start != offset
        || end.checked_sub(start).and_then(|v| v.checked_add(1)) != Some(length as u64)
        || end >= total
        || payload.bytes.len() != length
    {
        return Err(invalid(
            "terrain HTTP range length/offset does not match its request",
        ));
    }
    if let Some(len) = payload.header("content-length")?
        && len.parse::<u64>().ok() != Some(length as u64)
    {
        return Err(invalid("terrain HTTP Content-Length disagrees with range"));
    }
    Ok(total)
}

/// [`probe`] with an optional bearer token ([`fetch_with`]).
pub(crate) fn probe_with(
    url: &str,
    bearer: Option<&str>,
    control: &TerrainReadControl,
) -> Result<SourceRevision> {
    let response = fetch_with(url, Some((0, 1)), None, bearer, 1, control)?;
    if response.missing.is_some() {
        return Err(invalid("remote terrain source is missing"));
    }
    let content_length = content_range(&response, 0, 1)?;
    let etag = response.header("etag")?.ok_or_else(|| {
        invalid("remote terrain has no strong ETag; acquire an immutable local copy")
    })?;
    validate_etag(etag)?;
    Ok(SourceRevision::Remote {
        etag: etag.into(),
        content_length,
        last_modified: response.header("last-modified")?.map(str::to_owned),
    })
}

#[cfg(test)]
mod tests {
    use super::validate_etag;

    /// The terrain range reader of a build without the libcurl shim (see
    /// `crate::http::transport_available`) reports that, and sends nothing.
    #[cfg(carto_no_http_transport)]
    #[test]
    fn a_build_without_a_transport_refuses_terrain_requests() {
        let control = carto_terrain::TerrainReadControl::new(1 << 20).unwrap();
        let error = super::fetch(
            "https://example.invalid/dem.tif",
            Some((0, 16)),
            None,
            1024,
            &control,
        )
        .err()
        .expect("nothing can be fetched");
        assert_eq!(
            error.to_string(),
            format!("terrain I/O failed: {}", crate::http::TRANSPORT_UNAVAILABLE)
        );
    }
    #[test]
    fn validators_are_one_strong_opaque_tag_not_if_match_lists() {
        for valid in ["\"opaque\"", "\"a,b\"", "\"\""] {
            assert!(validate_etag(valid).is_ok());
        }
        for invalid in [
            "W/\"weak\"",
            "\"a\", \"b\"",
            "\"a b\"",
            "\"a\"b\"",
            "*",
            "\"line\nfeed\"",
        ] {
            assert!(validate_etag(invalid).is_err(), "{invalid:?}");
        }
    }
}
