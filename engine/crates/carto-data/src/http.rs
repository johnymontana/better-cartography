//! A bounded, cancellable HTTP GET for data acquisition (#336).
//!
//! It runs on the libcurl shim terrain already links (`carto_http_fetch`, of
//! which terrain's `carto_terrain_http_fetch` is the GET form, in
//! `terrain/http_shim.c`), so no second HTTP client or async runtime enters
//! the engine. Unlike terrain's wrapper it returns the status, headers and
//! body of every response, 4xx and 5xx included: an acquisition job needs
//! `Retry-After` on a 429 and the status of a 404 to report it.
//!
//! - `range` asks for `bytes=start-end` (inclusive); a server that ignores
//!   it answers 200 with the whole body, which the caller sees as such.
//! - `limit` bounds the body: the write callback aborts past it
//!   ([`HttpError::TooLarge`]). On 429 only, the bounded body prefix and
//!   headers survive the abort to charge the request and observe backoff.
//! - `timeout` is a deadline checked in the progress callback, which libcurl
//!   calls while it waits for headers too, so a server that never answers
//!   ends in [`HttpError::Timeout`]. The shim's own 30 s cap still applies.
//! - `cancel` is polled in the same callbacks: setting it aborts the
//!   transfer mid-body ([`HttpError::Cancelled`]).
//! - URLs with user information or a scheme other than http(s) are refused
//!   before anything is sent; a bearer token goes in a header only and is
//!   never part of a diagnostic.
//! - Every request identifies the app ([`USER_AGENT`]), as GDAL's requests
//!   do (`GDAL_HTTP_USERAGENT`). Acquisition requests send
//!   `Cache-Control: no-cache` so a validated range is never a stale copy;
//!   [`fetch_cacheable`], for public tile hosts and their CDNs, does not.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// One GET.
#[derive(Debug, Clone, Copy)]
pub struct HttpRequest<'a> {
    pub url: &'a str,
    /// Inclusive byte range `(first, last)`.
    pub range: Option<(u64, u64)>,
    /// A strong ETag (`"rev-1"`) sent as `If-Match`.
    pub if_match: Option<&'a str>,
    /// Sent as `Authorization: Bearer …`; never logged.
    pub bearer: Option<&'a str>,
    /// Most body bytes accepted.
    pub limit: usize,
    pub timeout: Duration,
}

/// What the server answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpResponse {
    pub status: u16,
    /// libcurl's HTTP request and response header sizes. These contain
    /// only byte counts, never raw credentials or request addresses.
    pub request_bytes: u64,
    pub header_bytes: u64,
    /// Lower-case names; a repeated field keeps every value in order.
    pub headers: BTreeMap<String, Vec<String>>,
    pub bytes: Vec<u8>,
}

impl HttpResponse {
    /// The field's single value; `None` when absent or repeated.
    pub fn header(&self, name: &str) -> Option<&str> {
        match self.headers.get(&name.to_ascii_lowercase()) {
            Some(values) if values.len() == 1 => Some(values[0].trim()),
            _ => None,
        }
    }

    /// Seconds to wait before another request. Callers retain their own
    /// policy for a missing, invalid or repeated header.
    pub fn retry_after_seconds(&self) -> Option<u64> {
        self.retry_delay_at(unix_seconds())
    }

    /// Convert a relative wait once at receipt. An absolute HTTP date must
    /// not move forward when the checkpoint is written or reopened.
    pub fn retry_after_deadline(&self, fallback_seconds: u64) -> u64 {
        let now = unix_seconds();
        now.saturating_add(self.retry_delay_at(now).unwrap_or(fallback_seconds))
    }

    fn retry_delay_at(&self, now: u64) -> Option<u64> {
        let value = self.header("retry-after")?;
        if !value.is_empty() && value.bytes().all(|c| c.is_ascii_digit()) {
            // Apply the invalid-header policy to an unrepresentable delay.
            // Persisting a saturated value would block every plan on this
            // host and pass a non-calendar timestamp to the native UI.
            let delay = value.parse::<u64>().ok()?;
            let last_http_second = 253_402_300_799; // 9999-12-31 23:59:59 UTC
            return (now.checked_add(delay)? <= last_http_second).then_some(delay);
        }
        let date = http_date(value, now)?;
        let deadline = date.and_utc().timestamp().max(0) as u64;
        Some(deadline.saturating_sub(now))
    }
}

fn unix_seconds() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

/// RFC 9110 §5.6.7 requires recipients to accept all three HTTP-date forms.
fn http_date(value: &str, now: u64) -> Option<chrono::NaiveDateTime> {
    use chrono::{Datelike, Months, NaiveDateTime};
    if !value.is_ascii() {
        return None;
    }
    if value.as_bytes().get(3) == Some(&b',') {
        return NaiveDateTime::parse_from_str(value, "%a, %d %b %Y %H:%M:%S GMT").ok();
    }
    if !value.contains(',') {
        return NaiveDateTime::parse_from_str(value, "%a %b %e %H:%M:%S %Y").ok();
    }

    // RFC 850 uses a two-digit year. Resolve it relative to the response
    // time, not the date library's fixed century, then check the weekday.
    let (weekday, rest) = value.split_once(", ")?;
    let date = NaiveDateTime::parse_from_str(rest, "%d-%b-%y %H:%M:%S GMT").ok()?;
    let cutoff = chrono::DateTime::from_timestamp(i64::try_from(now).ok()?, 0)?
        .naive_utc()
        .checked_add_months(Months::new(600))?;
    let year = cutoff.year() - (cutoff.year() - date.year()).rem_euclid(100);
    let mut date = date.with_year(year)?;
    if date > cutoff {
        date = date.with_year(year - 100)?;
    }
    (date.format("%A").to_string() == weekday).then_some(date)
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum HttpError {
    #[error("the request was cancelled")]
    Cancelled,
    #[error("the server did not answer in time")]
    Timeout,
    #[error("the response is larger than {limit} bytes")]
    TooLarge { limit: usize },
    #[error("invalid URL: {0}")]
    InvalidUrl(String),
    #[error("{0}")]
    Transport(String),
}

/// Networking denied (#835): every request through this module and the
/// terrain range reader (the engine's own libcurl shim, `carto_http_fetch`)
/// is refused before anything is sent while the process is denied
/// ([`deny_network`], `carto … --offline`) or the calling thread is inside a
/// [`NetworkDenied`] scope. What an offline inspection (catalog search,
/// describe, plan) runs under, so one that tried to send would fail rather
/// than reach a provider.
pub const NETWORK_DENIED: &str = "networking is denied";

static PROCESS_DENIED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

thread_local! {
    // Thread-local so unrelated background transfers cannot affect an
    // offline replay. Only count calls that reached the transport guard.
    static DENIED_ATTEMPTS: Cell<u64> = const { Cell::new(0) };
    static THREAD_DENIED: Cell<u32> = const { Cell::new(0) };
}

/// Deny networking for the rest of the process: `carto … --offline`.
pub fn deny_network() {
    PROCESS_DENIED.store(true, Ordering::Release);
}

/// Whether a request sent now, on this thread, would be refused.
pub fn network_denied() -> bool {
    PROCESS_DENIED.load(Ordering::Acquire) || THREAD_DENIED.with(|d| d.get() > 0)
}

/// Networking denied on this thread while the guard lives (nested scopes
/// stack).
#[must_use = "networking is denied only while the guard lives"]
pub struct NetworkDenied {
    _not_send: std::marker::PhantomData<*const ()>,
}

impl NetworkDenied {
    /// Attempts rejected on this thread across all denial scopes.
    pub fn rejected_requests() -> u64 {
        DENIED_ATTEMPTS.with(Cell::get)
    }

    pub fn enter() -> NetworkDenied {
        THREAD_DENIED.with(|d| d.set(d.get() + 1));
        NetworkDenied {
            _not_send: std::marker::PhantomData,
        }
    }
}

impl Drop for NetworkDenied {
    fn drop(&mut self) {
        THREAD_DENIED.with(|d| d.set(d.get().saturating_sub(1)));
    }
}

/// What every request through this module and the terrain range reader
/// reports in a build that has no HTTP transport (see
/// [`transport_available`]).
pub const TRANSPORT_UNAVAILABLE: &str = "network transport is not available in this build";

/// Whether this build links the engine's HTTP transport, the libcurl shim in
/// `terrain/http_shim.c`. `build.rs` leaves it out for iOS, whose SDK has no
/// libcurl (and, to test that mode on another target, when
/// `CARTO_NO_HTTP_TRANSPORT` is set), and sets `carto_no_http_transport`.
/// Without it nothing is sent: a request with a valid URL fails with
/// [`TRANSPORT_UNAVAILABLE`].
pub const fn transport_available() -> bool {
    cfg!(not(carto_no_http_transport))
}

/// Sent with every request; the same value GDAL's requests send.
pub const USER_AGENT: &str = concat!("BetterCartography/", env!("CARGO_PKG_VERSION"));

/// Most URL bytes accepted.
const MAX_URL: usize = 64 * 1024;

// Public cpl_http.h layout, as terrain/http.rs declares it.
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
    fn carto_http_fetch(
        url: *const c_char,
        headers: *const c_char,
        progress: Option<unsafe extern "C" fn(f64, *const c_char, *mut c_void) -> c_int>,
        progress_arg: *mut c_void,
        write: Option<unsafe extern "C" fn(*mut c_void, usize, usize, *mut c_void) -> usize>,
        write_arg: *mut c_void,
        http_status: *mut std::ffi::c_long,
        head: c_int,
        follow: c_int,
        sent: *mut std::ffi::c_long,
        received: *mut std::ffi::c_long,
        require_partial: c_int,
        aws_userpwd: *const c_char,
        aws_scope: *const c_char,
    ) -> *mut HttpResult;
}
unsafe extern "C" {
    fn CPLHTTPDestroyResult(result: *mut HttpResult);
}

/// [`perform_with_auth`] refuses before this point. Return the shim's null
/// result as a safeguard when no host transport is available.
#[cfg(carto_no_http_transport)]
#[allow(clippy::too_many_arguments)]
unsafe fn carto_http_fetch(
    _url: *const c_char,
    _headers: *const c_char,
    _progress: Option<unsafe extern "C" fn(f64, *const c_char, *mut c_void) -> c_int>,
    _progress_arg: *mut c_void,
    _write: Option<unsafe extern "C" fn(*mut c_void, usize, usize, *mut c_void) -> usize>,
    _write_arg: *mut c_void,
    _http_status: *mut std::ffi::c_long,
    _head: c_int,
    _follow: c_int,
    _sent: *mut std::ffi::c_long,
    _received: *mut std::ffi::c_long,
    _require_partial: c_int,
    _aws_userpwd: *const c_char,
    _aws_scope: *const c_char,
) -> *mut HttpResult {
    std::ptr::null_mut()
}

struct Response(*mut HttpResult);
impl Drop for Response {
    fn drop(&mut self) {
        unsafe { CPLHTTPDestroyResult(self.0) };
    }
}

/// Shared by both callbacks; only touched on the calling thread while the
/// synchronous transfer runs.
struct Transfer<'a> {
    bytes: RefCell<Vec<u8>>,
    limit: usize,
    exceeded: Cell<bool>,
    timed_out: Cell<bool>,
    cancelled: Cell<bool>,
    deadline: Instant,
    cancel: &'a AtomicBool,
}

impl Transfer<'_> {
    /// `false` once the transfer must stop.
    fn go_on(&self) -> bool {
        if self.cancel.load(Ordering::Acquire) {
            self.cancelled.set(true);
            return false;
        }
        if Instant::now() >= self.deadline {
            self.timed_out.set(true);
            return false;
        }
        true
    }
}

unsafe extern "C" fn progress(_: f64, _: *const c_char, user: *mut c_void) -> c_int {
    if user.is_null() {
        return 0;
    }
    // SAFETY: `fetch` passes its `Transfer`, alive for the whole call.
    let transfer = unsafe { &*(user.cast::<Transfer<'_>>()) };
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        c_int::from(transfer.go_on())
    }))
    .unwrap_or(0)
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
    // SAFETY: as in `progress`.
    let transfer = unsafe { &*(user.cast::<Transfer<'_>>()) };
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let Some(len) = size.checked_mul(count) else {
            transfer.exceeded.set(true);
            return 0;
        };
        if !transfer.go_on() {
            return 0;
        }
        let mut bytes = transfer.bytes.borrow_mut();
        let accepted = len.min(transfer.limit.saturating_sub(bytes.len()));
        bytes.extend_from_slice(unsafe {
            std::slice::from_raw_parts(buffer.cast::<u8>(), accepted)
        });
        if accepted < len {
            transfer.exceeded.set(true);
            return 0;
        }
        len
    }))
    .unwrap_or(0)
}

fn check_url(url: &str) -> Result<(), HttpError> {
    if url.len() > MAX_URL {
        return Err(HttpError::InvalidUrl("the URL is too long".into()));
    }
    let parsed =
        url::Url::parse(url).map_err(|e| HttpError::InvalidUrl(format!("not a URL: {e}")))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(HttpError::InvalidUrl(format!(
            "only http and https are fetched, not {}",
            parsed.scheme()
        )));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(HttpError::InvalidUrl(
            "a URL must not carry user information; credentials are profile references".into(),
        ));
    }
    Ok(())
}

fn header_value_ok(value: &str) -> bool {
    !value.is_empty() && !value.contains(['\r', '\n', '\0'])
}

/// GET `request.url`; see the module documentation.
pub fn fetch(request: &HttpRequest<'_>, cancel: &AtomicBool) -> Result<HttpResponse, HttpError> {
    perform(request, cancel, false, true, true)
}

/// One request with no redirects. Use for API keys bound to an exact endpoint.
pub fn fetch_once(
    request: &HttpRequest<'_>,
    cancel: &AtomicBool,
) -> Result<HttpResponse, HttpError> {
    perform(request, cancel, false, false, true)
}

/// [`fetch`] without `Cache-Control: no-cache`: a map tile (#272) may come
/// from a CDN's cache, as public tile hosts' usage policies expect.
pub fn fetch_cacheable(
    request: &HttpRequest<'_>,
    cancel: &AtomicBool,
) -> Result<HttpResponse, HttpError> {
    perform(request, cancel, false, true, false)
}

/// One GET, including a redirect as its own response. Callers reviewing
/// an untrusted address must decide whether any next hop is allowed.
pub fn fetch_one(
    request: &HttpRequest<'_>,
    cancel: &AtomicBool,
) -> Result<HttpResponse, HttpError> {
    perform(request, cancel, false, false, true)
}

/// Most redirects [`fetch_same_origin`] follows, as the shim's own cap.
const MAX_REDIRECTS: usize = 5;

/// [`fetch`], but a redirect is followed only to the request's own origin
/// (scheme, host and port): a redirect elsewhere is
/// [`HttpError::Transport`] naming the other host, and nothing is sent to
/// it. A WFS or OGC API service (#349) promises the user its requests, and
/// the area's bounding box in them, go to its host only.
pub fn fetch_same_origin(
    request: &HttpRequest<'_>,
    cancel: &AtomicBool,
) -> Result<HttpResponse, HttpError> {
    fetch_same_origin_with(*request, false, |req, send| send(&req, cancel), |e| e)
}

/// A single request with automatic redirects disabled.
pub type HttpHop = fn(&HttpRequest<'_>, &AtomicBool) -> Result<HttpResponse, HttpError>;

/// Follow same-origin GET or HEAD redirects one response at a time. The
/// caller wraps each no-follow request in its own reservation, cancellation
/// check and accounting. This keeps the redirect checks identical for
/// tracked jobs and ordinary service reads. All hops share the original
/// request deadline, even when each has its own body reservation.
pub fn fetch_same_origin_with<E>(
    mut request: HttpRequest<'_>,
    head_only: bool,
    mut hop: impl FnMut(HttpRequest<'_>, HttpHop) -> Result<HttpResponse, E>,
    fail: impl Fn(HttpError) -> E,
) -> Result<HttpResponse, E> {
    let send: HttpHop = if head_only {
        request.range = None;
        request.limit = 0;
        |req, cancel| perform(req, cancel, true, false, true)
    } else {
        |req, cancel| perform(req, cancel, false, false, true)
    };
    let started = Instant::now();
    check_url(request.url).map_err(&fail)?;
    let mut at = url::Url::parse(request.url)
        .map_err(|e| fail(HttpError::InvalidUrl(format!("not a URL: {e}"))))?;
    let origin = at.origin();
    let mut visited = std::collections::BTreeSet::new();
    for _ in 0..=MAX_REDIRECTS {
        // Fragments are not sent to the server and cannot distinguish hops.
        at.set_fragment(None);
        if !visited.insert(at.to_string()) {
            return Err(fail(HttpError::Transport("redirect cycle".into())));
        }
        let timeout = request.timeout.saturating_sub(started.elapsed());
        if timeout.is_zero() {
            return Err(fail(HttpError::Timeout));
        }
        let response = hop(
            HttpRequest {
                url: at.as_str(),
                timeout,
                ..request
            },
            send,
        )?;
        if !matches!(response.status, 301 | 302 | 303 | 307 | 308) {
            return Ok(response);
        }
        let Some(location) = response.header("location") else {
            return Ok(response);
        };
        let next = at.join(location).map_err(|e| {
            fail(HttpError::Transport(format!(
                "the server redirected to an invalid URL ({e})"
            )))
        })?;
        if next.origin() != origin {
            return Err(fail(HttpError::Transport(format!(
                "the server redirected to {}://{}, another host; requests stay on {}",
                next.scheme(),
                next.host_str().unwrap_or_default(),
                origin.ascii_serialization()
            ))));
        }
        check_url(next.as_str()).map_err(&fail)?;
        at = next;
    }
    Err(fail(HttpError::Transport("too many redirects".into())))
}

/// HEAD `request.url`: the status and headers, no body (`bytes` is empty).
/// How an acquisition learns a file's size and validator before it reads
/// any of it. `range` is not sent.
pub fn head(request: &HttpRequest<'_>, cancel: &AtomicBool) -> Result<HttpResponse, HttpError> {
    perform(
        &HttpRequest {
            range: None,
            ..*request
        },
        cancel,
        true,
        true,
        true,
    )
}

/// A single no-redirect hop for a bounded range reader. An ignored
/// Range returns status 200 and headers only, with no body accepted.
pub fn partial_hop(
    request: &HttpRequest<'_>,
    cancel: &AtomicBool,
) -> Result<HttpResponse, HttpError> {
    if request.range.is_none() {
        return Err(HttpError::InvalidUrl("a byte interval is required".into()));
    }
    perform_with_auth(request, cancel, false, false, true, true, None)
}

fn perform(
    request: &HttpRequest<'_>,
    cancel: &AtomicBool,
    head: bool,
    follow: bool,
    no_cache: bool,
) -> Result<HttpResponse, HttpError> {
    perform_with_auth(request, cancel, head, follow, no_cache, false, None)
}

/// A closed list of reviewed USGS buckets. Neither host nor signing
/// region is supplied by STAC, the user or the assistant.
#[derive(Clone, Copy)]
pub enum S3Distribution {
    Naip,
    Landsat,
}

impl S3Distribution {
    fn scope(self) -> &'static CStr {
        match self {
            Self::Naip | Self::Landsat => c"aws:amz:us-west-2:s3",
        }
    }

    fn permits(self, url: &str) -> bool {
        match self {
            // Never sign a path derived from a catalog response, including
            // another product or year in the same bucket.
            Self::Naip => url
                .strip_prefix("https://naip-analytic.s3.us-west-2.amazonaws.com/")
                .is_some_and(|key| matches!(key,
                    "co/2023/30cm/rgbir_cog/40105/m_4010562_se_13_030_20230925_20240104.tif"
                    | "co/2023/30cm/rgbir_cog/39105/m_3910506_ne_13_030_20230925_20240104.tif"
                    | "co/2021/60cm/rgbir_cog/39105/06/m_3910506_ne_13_060_20210727.tif"
                    | "co/2021/60cm/rgbir_cog/40105/62/m_4010562_se_13_060_20210726.tif"
                )),
            Self::Landsat=>url.strip_prefix("https://usgs-landsat.s3.us-west-2.amazonaws.com/collection02/level-2/standard/oli-tirs/")
                .and_then(|path|path.strip_suffix(".TIF")).is_some_and(|p|
                    p.len() < 240 && p.bytes().all(|c| c.is_ascii_alphanumeric() || b"_/".contains(&c)))
        }
    }
}

/// A separate transport for reviewed Requester Pays origins.
/// This key type never becomes a bearer token, URL or Debug value.
struct SigningKey<'a> {
    scope: &'static CStr,
    pair: CString,
    session: Option<&'a str>,
}

fn signing_key(secret: &str, distribution: S3Distribution) -> Result<SigningKey<'_>, HttpError> {
    let refusal = || {
        HttpError::InvalidUrl("Use an AWS access key ID, secret access key and (for temporary keys) session token in Catalog Connections.".into())
    };
    let (id, rest) = secret.split_once(':').ok_or_else(refusal)?;
    let (key, session) = rest
        .split_once(':')
        .map_or((rest, None), |(key, token)| (key, Some(token)));
    let valid = |c: u8| c.is_ascii_alphanumeric() || b"+/=".contains(&c);
    if id.len() != 20
        || !id
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
        || !(id.starts_with("AKIA") || id.starts_with("ASIA"))
        || id.starts_with("ASIA") != session.is_some()
        || key.len() != 40
        || !key.bytes().all(valid)
        || session.is_some_and(|v| v.is_empty() || v.len() > 4000 || !v.bytes().all(valid))
    {
        return Err(refusal());
    }
    Ok(SigningKey {
        scope: distribution.scope(),
        pair: CString::new(&secret[..id.len() + 1 + key.len()]).map_err(|_| refusal())?,
        session,
    })
}

/// Local format check only. Does not authenticate or send the credential.
pub fn valid_aws_key(secret: &str) -> bool {
    signing_key(secret, S3Distribution::Landsat).is_ok()
}

/// Exactly one signed HEAD or validator-bound ranged GET; no automatic
/// retry or redirect. The host supplied consent before issuing the job.
pub fn requester_pays_fetch(
    request: &HttpRequest<'_>,
    cancel: &AtomicBool,
    head: bool,
    secret: &str,
    distribution: S3Distribution,
) -> Result<HttpResponse, HttpError> {
    if !distribution.permits(request.url)
        || request.bearer.is_some()
        || if head {
            request.range.is_some()
        } else {
            request.if_match.is_none()
                || request.range.is_none_or(|(start, end)| {
                    end.checked_sub(start).and_then(|n| n.checked_add(1))
                        != Some(request.limit as u64)
                })
        }
    {
        return Err(HttpError::InvalidUrl(
            "Requester Pays requires a reviewed S3 imagery window".into(),
        ));
    }
    perform_with_auth(
        request,
        cancel,
        head,
        false,
        true,
        !head,
        Some(signing_key(secret, distribution)?),
    )
}

fn perform_with_auth(
    request: &HttpRequest<'_>,
    cancel: &AtomicBool,
    head: bool,
    follow: bool,
    no_cache: bool,
    require_partial: bool,
    aws: Option<SigningKey<'_>>,
) -> Result<HttpResponse, HttpError> {
    if cancel.load(Ordering::Acquire) {
        return Err(HttpError::Cancelled);
    }
    if network_denied() {
        DENIED_ATTEMPTS.with(|n| n.set(n.get().saturating_add(1)));
        return Err(HttpError::Transport(NETWORK_DENIED.into()));
    }
    if !transport_available() {
        return Err(HttpError::Transport(TRANSPORT_UNAVAILABLE.into()));
    }
    check_url(request.url)?;
    let mut headers = format!("Accept-Encoding: identity\r\nUser-Agent: {USER_AGENT}\r\n");
    if no_cache {
        headers.push_str("Cache-Control: no-cache\r\n");
    }
    if let Some((first, last)) = request.range {
        if last < first {
            return Err(HttpError::InvalidUrl("an empty byte range".into()));
        }
        headers.push_str(&format!("Range: bytes={first}-{last}\r\n"));
    }
    if let Some(etag) = request.if_match {
        if !header_value_ok(etag) {
            return Err(HttpError::InvalidUrl("an invalid If-Match value".into()));
        }
        headers.push_str(&format!("If-Match: {etag}\r\n"));
    }
    if let Some(key) = &aws {
        headers.push_str("x-amz-request-payer: requester\r\n");
        if let Some(token) = key.session {
            headers.push_str(&format!("x-amz-security-token: {token}\r\n"));
        }
    }
    if let Some(token) = request.bearer {
        if !header_value_ok(token) {
            return Err(HttpError::InvalidUrl("an invalid credential value".into()));
        }
        headers.push_str(&format!("Authorization: Bearer {token}\r\n"));
    }
    let url = CString::new(request.url).map_err(|_| HttpError::InvalidUrl("NUL in URL".into()))?;
    let headers =
        CString::new(headers).map_err(|_| HttpError::InvalidUrl("NUL in header".into()))?;
    let mut initial = Vec::new();
    initial
        .try_reserve(request.limit.min(1 << 20))
        .map_err(|e| HttpError::Transport(format!("allocating the response: {e}")))?;
    let transfer = Transfer {
        bytes: RefCell::new(initial),
        limit: request.limit,
        exceeded: Cell::new(false),
        timed_out: Cell::new(false),
        cancelled: Cell::new(false),
        deadline: Instant::now() + request.timeout,
        cancel,
    };
    let arg = (&transfer as *const Transfer<'_>)
        .cast_mut()
        .cast::<c_void>();
    let mut http_status = 0;
    let (mut sent, mut received) = (0, 0);
    let raw = unsafe {
        carto_http_fetch(
            url.as_ptr(),
            headers.as_ptr(),
            Some(progress),
            arg,
            Some(write),
            arg,
            &mut http_status,
            c_int::from(head),
            c_int::from(follow),
            &mut sent,
            &mut received,
            c_int::from(require_partial),
            aws.as_ref()
                .map_or(std::ptr::null(), |key| key.pair.as_ptr()),
            aws.as_ref()
                .map_or(std::ptr::null(), |key| key.scope.as_ptr()),
        )
    };
    if raw.is_null() {
        return Err(HttpError::Transport(
            "the HTTP transport is unavailable".into(),
        ));
    }
    let response = Response(raw);
    let result = unsafe { &*response.0 };
    if transfer.cancelled.get() || cancel.load(Ordering::Acquire) {
        return Err(HttpError::Cancelled);
    }
    if transfer.timed_out.get() {
        return Err(HttpError::Timeout);
    }
    if transfer.exceeded.get() {
        // An error page can exceed even a one-byte probe. Only our own
        // body limit may interrupt a 429 and still preserve Retry-After.
        const CURLE_WRITE_ERROR: c_int = 23;
        if http_status != 429 || result.status != CURLE_WRITE_ERROR {
            return Err(HttpError::TooLarge {
                limit: request.limit,
            });
        }
    } else if result.status != 0 {
        // CURLE_OPERATION_TIMEDOUT (28): the shim's own transfer cap.
        if result.status == 28 {
            return Err(HttpError::Timeout);
        }
        let what = match result.status {
            6 => "the host name did not resolve",
            7 => "the connection was refused",
            18 => "the response ended before its declared length",
            47 => "too many redirects",
            52 => "the server closed the connection without a response",
            56 => "the connection failed while receiving",
            _ => "the transfer failed",
        };
        let status = u16::try_from(http_status)
            .ok()
            .filter(|s| *s != 0)
            .map_or(String::new(), |s| format!(" (HTTP {s})"));
        return Err(HttpError::Transport(format!(
            "{what}{status} [curl {}]",
            result.status
        )));
    }
    let status = u16::try_from(http_status)
        .ok()
        .filter(|s| (100..=599).contains(s))
        .ok_or_else(|| HttpError::Transport("no HTTP status".into()))?;
    let mut parsed = BTreeMap::<String, Vec<String>>::new();
    if !result.headers.is_null() {
        // The shim keeps at most 256 fields of the final response.
        for i in 0..1024 {
            let p = unsafe { *result.headers.add(i) };
            if p.is_null() {
                break;
            }
            let line = unsafe { CStr::from_ptr(p) }.to_string_lossy();
            if let Some((key, value)) = line.split_once('=') {
                parsed
                    .entry(key.trim().to_ascii_lowercase())
                    .or_default()
                    .push(value.trim().to_owned());
            }
        }
    }
    Ok(HttpResponse {
        status,
        request_bytes: sent.max(0) as u64,
        header_bytes: received.max(0) as u64,
        headers: parsed,
        bytes: transfer.bytes.into_inner(),
    })
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use carto_testkit::catalog::server::{Fault, FaultServer, Gate, Resource};

    use super::*;

    const BODY: &[u8] = b"0123456789abcdefghijklmnopqrstuvwxyz";

    fn get(url: &str) -> HttpRequest<'_> {
        HttpRequest {
            url,
            range: None,
            if_match: None,
            bearer: None,
            limit: 1 << 20,
            timeout: Duration::from_secs(10),
        }
    }

    fn served() -> (FaultServer, String) {
        let server = FaultServer::start();
        server.set_resource(
            "/a.bin",
            Resource::new(BODY.to_vec(), "\"rev-1\"", "application/octet-stream"),
        );
        let url = server.url("/a.bin");
        (server, url)
    }

    /// #835: inside a [`NetworkDenied`] scope nothing is sent, through the
    /// GET, HEAD and same-origin paths alike; the scope stacks and ends with
    /// its guard, and another thread is not denied by it.
    #[test]
    fn denied_network_sends_nothing_until_the_scope_ends() {
        let (server, url) = served();
        let never = AtomicBool::new(false);
        {
            let rejected = NetworkDenied::rejected_requests();
            let _outer = NetworkDenied::enter();
            {
                let _inner = NetworkDenied::enter();
                assert!(network_denied());
            }
            assert!(network_denied(), "the outer scope still denies");
            for result in [
                fetch(&get(&url), &never),
                fetch_cacheable(&get(&url), &never),
                fetch_same_origin(&get(&url), &never),
                head(&get(&url), &never),
            ] {
                assert_eq!(result, Err(HttpError::Transport(NETWORK_DENIED.into())));
            }
            assert_eq!(NetworkDenied::rejected_requests() - rejected, 4);
            let other = std::thread::spawn(network_denied).join().unwrap();
            assert!(!other, "a scope denies its own thread only");
        }
        assert!(server.requests_for("/a.bin").is_empty(), "nothing was sent");
        assert!(!network_denied());
        assert_eq!(fetch(&get(&url), &never).unwrap().bytes, BODY);
        assert_eq!(server.requests_for("/a.bin").len(), 1);
    }

    /// A build without the libcurl shim (every iOS build; any other target
    /// with `CARTO_NO_HTTP_TRANSPORT=1`) sends nothing, and each entry point
    /// says so. Denied networking is still reported as denied.
    #[cfg(carto_no_http_transport)]
    #[test]
    fn a_build_without_a_transport_refuses_every_request() {
        assert!(!transport_available());
        let (server, url) = served();
        let never = AtomicBool::new(false);
        for result in [
            fetch(&get(&url), &never),
            fetch_cacheable(&get(&url), &never),
            fetch_same_origin(&get(&url), &never),
            head(&get(&url), &never),
        ] {
            assert_eq!(
                result,
                Err(HttpError::Transport(TRANSPORT_UNAVAILABLE.into()))
            );
        }
        let _denied = NetworkDenied::enter();
        assert_eq!(
            fetch(&get(&url), &never),
            Err(HttpError::Transport(NETWORK_DENIED.into()))
        );
        assert!(server.requests_for("/a.bin").is_empty(), "nothing was sent");
    }

    /// `deny_network` denies every thread of the process (#835, `carto …
    /// --offline`). Run in a child copy of this test binary, filtered to
    /// this test with `CARTO_DENY_CHILD` set, so the flag never reaches the
    /// other tests.
    #[test]
    fn deny_network_denies_every_thread_of_the_process() {
        if std::env::var_os("CARTO_DENY_CHILD").is_some() {
            let (server, url) = served();
            deny_network();
            let never = AtomicBool::new(false);
            let url2 = url.clone();
            let elsewhere = std::thread::spawn(move || {
                fetch(&get(&url2), &AtomicBool::new(false)).unwrap_err()
            })
            .join()
            .unwrap();
            assert_eq!(elsewhere, HttpError::Transport(NETWORK_DENIED.into()));
            assert!(fetch(&get(&url), &never).is_err());
            assert!(server.requests_for("/a.bin").is_empty());
            return;
        }
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "http::tests::deny_network_denies_every_thread_of_the_process",
                "--test-threads=1",
            ])
            .env("CARTO_DENY_CHILD", "1")
            .status()
            .unwrap();
        assert!(status.success());
        assert!(!network_denied(), "the parent process is not denied");
    }

    #[test]
    fn http_range_is_206_with_content_range_and_validators() {
        let (server, url) = served();
        let never = AtomicBool::new(false);
        let r = fetch(
            &HttpRequest {
                range: Some((2, 5)),
                if_match: Some("\"rev-1\""),
                ..get(&url)
            },
            &never,
        )
        .unwrap();
        assert_eq!(r.status, 206);
        assert_eq!(r.bytes, b"2345");
        assert_eq!(r.header("Content-Range"), Some("bytes 2-5/36"));
        assert_eq!(r.header("etag"), Some("\"rev-1\""));
        assert!(r.header("last-modified").is_some());
        let logged = server.requests_for("/a.bin");
        assert_eq!(logged[0].headers["range"], "bytes=2-5");
        assert_eq!(logged[0].headers["if-match"], "\"rev-1\"");
        // A changed validator is 412, returned, not an error.
        let r = fetch(
            &HttpRequest {
                range: Some((0, 3)),
                if_match: Some("\"rev-0\""),
                ..get(&url)
            },
            &never,
        )
        .unwrap();
        assert_eq!(r.status, 412);
    }

    /// Every request names the app; only an acquisition request (`fetch`)
    /// asks past caches, a tile request (`fetch_cacheable`) does not.
    #[test]
    fn http_sends_the_user_agent_and_no_cache_only_when_asked() {
        let (server, url) = served();
        let never = AtomicBool::new(false);
        assert_eq!(fetch(&get(&url), &never).unwrap().status, 200);
        assert_eq!(fetch_cacheable(&get(&url), &never).unwrap().status, 200);
        let logged = server.requests_for("/a.bin");
        assert_eq!(logged.len(), 2);
        for request in &logged {
            assert_eq!(request.headers["user-agent"], USER_AGENT);
            assert_eq!(request.headers["accept-encoding"], "identity");
        }
        assert_eq!(logged[0].headers["cache-control"], "no-cache");
        assert!(!logged[1].headers.contains_key("cache-control"));
        assert!(USER_AGENT.starts_with("BetterCartography/"));
    }

    #[test]
    fn http_without_range_support_falls_back_to_200() {
        let server = FaultServer::start();
        server.set_resource(
            "/a.bin",
            Resource::new(BODY.to_vec(), "\"rev-1\"", "application/octet-stream"),
        );
        // A server that ignores Range answers 200 with the whole body and no
        // Content-Range; the caller sees exactly that.
        server.script(
            "/whole",
            vec![Fault::Malformed {
                mime: "application/octet-stream",
                body: BODY.to_vec(),
            }],
        );
        let never = AtomicBool::new(false);
        let r = fetch(
            &HttpRequest {
                range: Some((0, 3)),
                ..get(&server.url("/whole"))
            },
            &never,
        )
        .unwrap();
        assert_eq!(r.status, 200);
        assert_eq!(r.bytes, BODY);
        assert_eq!(r.header("content-range"), None);
        assert_eq!(
            server.requests_for("/whole")[0].headers["range"],
            "bytes=0-3"
        );
        // An unsatisfiable range is answered, not hidden.
        let r = fetch(
            &HttpRequest {
                range: Some((100, 200)),
                ..get(&server.url("/a.bin"))
            },
            &never,
        )
        .unwrap();
        assert_eq!(r.status, 416);
    }

    #[test]
    fn retry_after_accepts_http_dates_and_preserves_numeric_waits() {
        let mut response = HttpResponse {
            status: 429,
            request_bytes: 0,
            header_bytes: 0,
            headers: BTreeMap::new(),
            bytes: Vec::new(),
        };
        let at = 784_111_777; // Sun, 06 Nov 1994 08:49:37 GMT
        assert_eq!(response.retry_delay_at(at), None);
        for date in [
            "Sun, 06 Nov 1994 08:49:37 GMT",
            "Sunday, 06-Nov-94 08:49:37 GMT",
            "Sun Nov  6 08:49:37 1994",
        ] {
            response
                .headers
                .insert("retry-after".into(), vec![date.into()]);
            assert_eq!(response.retry_delay_at(at - 601), Some(601));
            assert_eq!(response.retry_delay_at(at + 1), Some(0));
        }
        let now = 1_767_225_600; // 2026-01-01 UTC
        for (value, expected) in [
            (" 240 ", Some(240)),
            ("0", Some(0)),
            ("18446744073709551616", None),
            ("18446744073709551615", None),
            ("253402300799", None),
            ("Sunday, 06-Nov-72 08:49:37 GMT", Some(3_245_647_777 - now)),
            ("Sunday, 06-Nov-94 08:49:37 GMT", Some(0)),
            ("Fri, 06 Nov 2099 08:49:37 GMT", Some(4_097_638_177 - now)),
            ("Fri, 06 Nov 2099 08:49:37 PST", None),
            ("", None),
            ("-1", None),
            ("+1", None),
            ("tomorrow", None),
        ] {
            response
                .headers
                .insert("retry-after".into(), vec![value.into()]);
            assert_eq!(response.retry_delay_at(now), expected, "{value}");
        }
        response
            .headers
            .insert("retry-after".into(), vec!["1".into(), "2".into()]);
        assert_eq!(response.retry_delay_at(now), None);
    }

    #[test]
    fn http_429_and_404_keep_status_and_headers() {
        let server = FaultServer::start();
        server.script("/slow", vec![Fault::RateLimited { retry_after_s: 30 }]);
        let never = AtomicBool::new(false);
        let r = fetch(&get(&server.url("/slow")), &never).unwrap();
        assert_eq!(r.status, 429);
        assert_eq!(r.header("retry-after"), Some("30"));
        let r = fetch(&get(&server.url("/missing")), &never).unwrap();
        assert_eq!(r.status, 404);
        assert_eq!(r.bytes, b"no such route");
    }

    #[test]
    fn oversized_429_keeps_the_deadline_and_only_the_reserved_body() {
        let server = FaultServer::start();
        server.script(
            "/busy",
            vec![Fault::Status {
                code: 429,
                headers: vec![("Retry-After".into(), "240".into())],
                body: b"try later".to_vec(),
            }],
        );
        let url = server.url("/busy");
        let request = HttpRequest {
            range: Some((0, 0)),
            limit: 1,
            ..get(&url)
        };
        let reply = partial_hop(&request, &AtomicBool::new(false)).unwrap();
        assert_eq!(reply.status, 429);
        assert_eq!(reply.retry_after_seconds(), Some(240));
        assert_eq!(reply.bytes, b"t");
    }

    #[test]
    fn http_truncated_body_and_limit_fail() {
        let server = FaultServer::start();
        server.script(
            "/cut",
            vec![Fault::Truncate {
                resource: Resource::new(BODY.to_vec(), "\"rev-1\"", "application/octet-stream"),
                after_bytes: 10,
            }],
        );
        let never = AtomicBool::new(false);
        let error = fetch(&get(&server.url("/cut")), &never).unwrap_err();
        assert!(
            matches!(&error, HttpError::Transport(m) if m.contains("before its declared length")),
            "{error:?}"
        );
        let (_server, url) = served();
        let error = fetch(
            &HttpRequest {
                limit: 8,
                ..get(&url)
            },
            &never,
        )
        .unwrap_err();
        assert_eq!(error, HttpError::TooLarge { limit: 8 });
    }

    #[test]
    fn http_hold_times_out_by_the_deadline() {
        let server = FaultServer::start();
        let gate = Gate::new();
        server.script("/held", vec![Fault::Hold(gate.clone())]);
        let never = AtomicBool::new(false);
        let started = Instant::now();
        let error = fetch(
            &HttpRequest {
                timeout: Duration::from_millis(1500),
                ..get(&server.url("/held"))
            },
            &never,
        )
        .unwrap_err();
        let waited = started.elapsed();
        gate.release();
        assert_eq!(error, HttpError::Timeout);
        assert!(waited < Duration::from_secs(6), "{waited:?}");
    }

    #[test]
    fn http_cancel_mid_body_stops_the_transfer() {
        let server = FaultServer::start();
        let gate = Gate::new();
        let big = vec![7u8; 64 * 1024];
        server.script(
            "/paused",
            vec![Fault::PauseBody {
                resource: Resource::new(big, "\"rev-1\"", "application/octet-stream"),
                after_bytes: 16 * 1024,
                gate: gate.clone(),
            }],
        );
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = cancel.clone();
        let url = server.url("/paused");
        let worker = std::thread::spawn(move || fetch(&get(&url), &flag));
        assert!(server.wait_for_sent("/paused", 16 * 1024, Duration::from_secs(10)));
        cancel.store(true, Ordering::Release);
        let result = worker.join().unwrap();
        gate.release();
        assert_eq!(result.unwrap_err(), HttpError::Cancelled);
        // A cancel before the call sends nothing.
        let before = server.requests().len();
        assert_eq!(
            fetch(&get(&server.url("/paused")), &cancel).unwrap_err(),
            HttpError::Cancelled
        );
        assert_eq!(server.requests().len(), before);
    }

    #[test]
    fn http_head_reads_size_and_validator_without_a_body() {
        let (server, url) = served();
        let never = AtomicBool::new(false);
        let r = head(&get(&url), &never).unwrap();
        assert_eq!(r.status, 200);
        assert!(r.bytes.is_empty());
        assert_eq!(r.header("content-length"), Some("36"));
        assert_eq!(r.header("etag"), Some("\"rev-1\""));
        let logged = server.requests_for("/a.bin");
        assert_eq!(logged[0].method, "HEAD");
        assert_eq!(logged[0].sent_body_bytes, 0);
    }

    #[test]
    fn http_refuses_userinfo_and_other_schemes() {
        let never = AtomicBool::new(false);
        for url in [
            "http://user:secret@127.0.0.1:1/a",
            "file:///etc/passwd",
            "ftp://127.0.0.1/a",
            "not a url",
        ] {
            let error = fetch(&get(url), &never).unwrap_err();
            assert!(
                matches!(error, HttpError::InvalidUrl(_)),
                "{url}: {error:?}"
            );
            assert!(!error.to_string().contains("secret"));
        }
    }

    /// #349: a redirect on the same origin is followed; one to another
    /// host is refused before anything is sent there.
    #[test]
    fn http_same_origin_follows_only_its_own_redirects() {
        let (server, url) = served();
        let other = FaultServer::start();
        other.set_resource(
            "/b.bin",
            Resource::new(BODY.to_vec(), "\"rev-1\"", "application/octet-stream"),
        );
        server.script(
            "/moved",
            vec![Fault::Redirect {
                code: 302,
                location: "/a.bin".into(),
            }],
        );
        server.script(
            "/away",
            vec![Fault::Redirect {
                code: 302,
                location: other.url("/b.bin"),
            }],
        );
        let never = AtomicBool::new(false);
        let r = fetch_same_origin(&get(&server.url("/moved")), &never).unwrap();
        assert_eq!((r.status, r.bytes.as_slice()), (200, BODY));
        let error = fetch_same_origin(&get(&server.url("/away")), &never).unwrap_err();
        assert!(
            matches!(&error, HttpError::Transport(m) if m.contains("another host")),
            "{error:?}"
        );
        assert!(other.requests().is_empty());
        // Plain fetch still follows it.
        assert_eq!(
            fetch(&get(&server.url("/away")), &never).unwrap().status,
            200
        );
        assert_eq!(other.requests().len(), 1);
        let _ = url;
    }

    #[test]
    fn same_origin_hops_obey_method_limits_and_stop_before_replaying_a_cycle() {
        let (server, _) = served();
        let cancel = AtomicBool::new(false);
        server.script(
            "/first",
            vec![Fault::Redirect {
                code: 307,
                location: "/second".into(),
            }],
        );
        server.script(
            "/second",
            vec![Fault::Redirect {
                code: 302,
                location: "/first#again".into(),
            }],
        );
        let url = server.url("/first");
        let mut hops = 0;
        let error = fetch_same_origin_with(
            get(&url),
            false,
            |req, send| {
                hops += 1;
                send(&req, &cancel)
            },
            |e| e,
        )
        .unwrap_err();
        assert!(error.to_string().contains("redirect cycle"));
        assert_eq!(hops, 2);
        assert_eq!(server.requests().len(), 2);

        server.script(
            "/second",
            vec![Fault::Redirect {
                code: 308,
                location: "a.bin".into(),
            }],
        );
        let mut charges = vec![];
        let mut timeouts = vec![];
        let reply = fetch_same_origin_with(
            HttpRequest {
                range: Some((0, 1)),
                ..get(&url)
            },
            true,
            |req, send| {
                charges.push(req.limit);
                timeouts.push(req.timeout);
                assert!(req.range.is_none());
                send(&req, &cancel)
            },
            |e| e,
        )
        .unwrap();
        assert_eq!(charges, [0, 0, 0]);
        assert!(timeouts.windows(2).all(|hops| hops[1] < hops[0]));
        assert_eq!(reply.status, 200);
        assert!(reply.bytes.is_empty());
        assert!(server.requests()[2..].iter().all(|r| r.method == "HEAD"));
    }

    #[test]
    fn same_origin_cannot_bypass_budget_or_expose_a_secret_on_redirect() {
        let (server, _) = served();
        let cancel = AtomicBool::new(false);
        let denied = server.url("/declined");
        server.script(
            "/declined",
            vec![Fault::Redirect {
                code: 302,
                location: "/a.bin".into(),
            }],
        );
        let mut remaining = 1u64;
        let error = fetch_same_origin_with(
            get(&denied),
            false,
            |req, send| {
                remaining = remaining.checked_sub(1).ok_or(HttpError::Cancelled)?;
                send(&req, &cancel)
            },
            |e| e,
        )
        .unwrap_err();
        assert_eq!(error, HttpError::Cancelled);
        assert!(server.requests_for("/a.bin").is_empty());

        let with_userinfo = server.url("/a.bin").replacen("://", "://name:secret@", 1);
        server.script(
            "/declined",
            vec![Fault::Redirect {
                code: 302,
                location: with_userinfo,
            }],
        );
        let error = fetch_same_origin(&get(&denied), &cancel).unwrap_err();
        assert!(matches!(&error, HttpError::InvalidUrl(_)));
        assert!(!error.to_string().contains("secret"));
        assert!(server.requests_for("/a.bin").is_empty());
    }

    #[test]
    fn landsat_signs_only_the_bounded_request() {
        use std::io::{Read, Write};
        let pair = format!("ASIA{}:{}:TESTTOKEN", "A".repeat(16), "z".repeat(40));
        let never = AtomicBool::new(false);
        let unsafe_target =
            get("https://usgs-landsat.s3.us-west-2.amazonaws.com.example.org/red.tif");
        assert!(
            requester_pays_fetch(&unsafe_target, &never, true, &pair, S3Distribution::Landsat)
                .is_err()
        );
        assert!(!valid_aws_key(&pair.replace(":TESTTOKEN", "")));
        assert!(!valid_aws_key(&format!("{pair}\r\n")));
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/red.TIF", listener.local_addr().unwrap());
        let reader = std::thread::spawn(move || {
            let (mut conn, _) = listener.accept().unwrap();
            let mut raw = vec![];
            while !raw.ends_with(b"\r\n\r\n") {
                let mut byte = [0_u8];
                conn.read_exact(&mut byte).unwrap();
                raw.extend(byte);
                assert!(raw.len() < 8192);
            }
            conn.write_all(b"HTTP/1.1 302 Found\r\nLocation: /other\r\nContent-Length: 0\r\n\r\n")
                .unwrap();
            String::from_utf8(raw).unwrap().to_ascii_lowercase()
        });
        let req = HttpRequest {
            range: Some((5, 7)),
            if_match: Some("\"tile\""),
            ..get(&url)
        };
        let reply = perform_with_auth(
            &req,
            &never,
            false,
            false,
            true,
            true,
            Some(signing_key(&pair, S3Distribution::Landsat).unwrap()),
        )
        .unwrap();
        assert_eq!(reply.status, 302);
        let request = reader.join().unwrap();
        assert!(request.contains("authorization: aws4-hmac-sha256 credential=asia"));
        assert!(request.contains("/us-west-2/s3/aws4_request"));
        assert!(request.contains("x-amz-request-payer: requester"));
        assert!(request.contains("x-amz-security-token: testtoken"));
        assert!(request.contains("range: bytes=5-7"));
        assert!(!request.contains(&"z".repeat(40)));
        assert!(!request.contains("bearer"));
    }

    #[test]
    fn landsat_signed_range_rejects_a_full_body_at_the_headers() {
        let (server, url) = served();
        server.script(
            "/a.bin",
            vec![Fault::Malformed {
                mime: "application/octet-stream",
                body: BODY.to_vec(),
            }],
        );
        let pair = format!("AKIA{}:{}", "A".repeat(16), "z".repeat(40));
        let req = HttpRequest {
            range: Some((5, 7)),
            limit: 3,
            if_match: Some("\"rev-1\""),
            ..get(&url)
        };
        let reply = perform_with_auth(
            &req,
            &AtomicBool::new(false),
            false,
            false,
            true,
            true,
            Some(signing_key(&pair, S3Distribution::Landsat).unwrap()),
        )
        .unwrap();
        assert_eq!(reply.status, 200);
        assert!(reply.bytes.is_empty());
        assert_eq!(server.requests_for("/a.bin").len(), 1);
    }

    #[test]
    fn http_bearer_is_sent_and_redacted_in_the_log() {
        let server = FaultServer::start();
        server.register_secret("tok-123");
        server.script(
            "/auth",
            vec![Fault::RequireBearer {
                token: "tok-123".into(),
                then: Box::new(Fault::Ok(Resource::new(
                    BODY.to_vec(),
                    "\"rev-1\"",
                    "application/octet-stream",
                ))),
            }],
        );
        let never = AtomicBool::new(false);
        let url = server.url("/auth");
        assert_eq!(fetch(&get(&url), &never).unwrap().status, 401);
        let r = fetch(
            &HttpRequest {
                bearer: Some("tok-123"),
                ..get(&url)
            },
            &never,
        )
        .unwrap();
        assert_eq!(r.status, 200);
        assert!(!format!("{:?}", server.requests()).contains("tok-123"));
    }
}
