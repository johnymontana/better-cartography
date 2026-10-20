//! A scripted loopback HTTP server for provider tests: pages, byte ranges,
//! conditional requests, changed assets, interrupted transfers, timeouts,
//! redirects, auth expiry, rate limits, missing and malformed payloads.
//!
//! It binds `127.0.0.1:0` only, serves one request per connection
//! (`Connection: close`) on a bounded set of handler threads, and never
//! sleeps to make a case happen: a test scripts each route, waits for a
//! logged request, and releases a [`Gate`] or fires an
//! [`on_request`](FaultServer::on_request) hook. Dropping the server
//! releases every gate, so a failing test cannot hang on a held response.
//!
//! A route is the request target's path plus its query string, exactly as
//! the client sends it (`/items?page=2`). Its [`Fault`] script is indexed by
//! how many requests the route has had since the script was set: the `n`th
//! request gets `steps[n]`, and the last step repeats. Only non-HEAD
//! requests count: a HEAD is answered from the step the next GET will get
//! (headers only), so a client that asks for the size first does not use
//! up a scripted fault.
//!
//! Every request takes a number from the server's [`Sequencer`] when it
//! arrives ([`LoggedRequest::seq`]) and another just before its response's
//! last byte or close leaves ([`LoggedRequest::end_seq`]). A subject under
//! test marks its own events on the same sequencer
//! (`seq.mark("commit:begin")`), so tests check ordering ("no commit while a
//! request is outstanding, body included") without timing.
//!
//! The request log is redacted when a request is captured
//! ([`super::redact`]): raw credentials are never stored.
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::ops::Range;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use super::redact::{redact_headers, redact_url};

/// Most handler threads alive at once; further connections wait in the
/// listen backlog until a handler finishes.
const MAX_HANDLERS: usize = 64;
/// Request header bytes read before a request is refused.
const MAX_HEADER_BYTES: usize = 16_384;
/// `Last-Modified` of a [`Resource::new`].
pub const DEFAULT_LAST_MODIFIED: &str = "Wed, 01 Jan 2020 00:00:00 GMT";

/// A one-shot latch a held response waits on. Releasing it, or dropping the
/// server, lets the response continue.
#[derive(Clone, Default)]
pub struct Gate(Arc<(Mutex<bool>, Condvar)>);

impl Gate {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn release(&self) {
        *self.0.0.lock().unwrap() = true;
        self.0.1.notify_all();
    }

    pub fn is_released(&self) -> bool {
        *self.0.0.lock().unwrap()
    }

    /// Wait until released (`true`) or until the server stops (`false`).
    fn wait(&self, stop: &AtomicBool) -> bool {
        let mut released = self.0.0.lock().unwrap();
        while !*released && !stop.load(Ordering::Acquire) {
            released = self
                .0
                .1
                .wait_timeout(released, Duration::from_millis(20))
                .unwrap()
                .0;
        }
        *released && !stop.load(Ordering::Acquire)
    }
}

/// Simulated bandwidth: the body is written `chunk_bytes` at a time with
/// `per_chunk` between chunks. It makes no claim about a real endpoint.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Throttle {
    pub chunk_bytes: usize,
    pub per_chunk: Duration,
}

/// The bytes a route serves and their validators.
#[derive(Clone)]
pub struct Resource {
    pub bytes: Arc<Vec<u8>>,
    /// Quoted, as on the wire: `"rev-1"`.
    pub etag: Option<String>,
    /// An IMF-fixdate, as on the wire.
    pub last_modified: Option<String>,
    pub mime: &'static str,
    /// `false` omits `Content-Length` (the body ends when the connection
    /// closes), which is what makes a size unknowable from a HEAD.
    pub content_length: bool,
}

impl Resource {
    /// `etag` must be quoted (`"\"rev-1\""`); `Last-Modified` is
    /// [`DEFAULT_LAST_MODIFIED`].
    pub fn new(bytes: Vec<u8>, etag: &str, mime: &'static str) -> Self {
        assert!(
            etag.starts_with('"') || etag.starts_with("W/\""),
            "an ETag is quoted on the wire: {etag}"
        );
        assert!(!etag.contains(['\r', '\n']));
        Self {
            bytes: Arc::new(bytes),
            etag: Some(etag.into()),
            last_modified: Some(DEFAULT_LAST_MODIFIED.into()),
            mime,
            content_length: true,
        }
    }

    pub fn with_last_modified(mut self, value: &str) -> Self {
        assert!(!value.contains(['\r', '\n']));
        self.last_modified = Some(value.into());
        self
    }

    pub fn without_validators(mut self) -> Self {
        self.etag = None;
        self.last_modified = None;
        self
    }

    pub fn without_content_length(mut self) -> Self {
        self.content_length = false;
        self
    }

    /// `sha256:<lowercase hex>` of the bytes.
    pub fn identity(&self) -> String {
        format!("sha256:{}", sha256_hex(&self.bytes))
    }
}

/// What the `n`th request to a route gets.
#[derive(Clone)]
pub enum Fault {
    /// The resource, with ranges, HEAD and conditional requests
    /// (`If-None-Match`, `If-Modified-Since`, `If-Range`, `If-Match`)
    /// answered against its ETag and Last-Modified.
    Ok(Resource),
    /// Any status (404, 500, 403 …) with this body and extra headers.
    Status {
        code: u16,
        body: Vec<u8>,
        headers: Vec<(String, String)>,
    },
    /// 429 with `Retry-After: retry_after_s`.
    RateLimited { retry_after_s: u64 },
    /// 301, 302, 307 or 308 to `location` (a route or an absolute URL).
    Redirect { code: u16, location: String },
    /// The full `Content-Length` of the resource, then `after_bytes` of the
    /// body, then the connection closes. Range headers are ignored, so a
    /// resuming client cannot complete a truncated asset.
    Truncate {
        resource: Resource,
        after_bytes: usize,
    },
    /// 200 with a payload that does not decode as `mime`.
    Malformed { mime: &'static str, body: Vec<u8> },
    /// No response until the gate is released (or the server drops), then
    /// the connection closes without one: a timeout.
    Hold(Gate),
    /// The resource's headers and `after_bytes` of its body, then nothing
    /// until the gate is released: an interrupted transfer or a late cancel.
    PauseBody {
        resource: Resource,
        after_bytes: usize,
        gate: Gate,
    },
    /// The connection closes without a response.
    Reset,
    /// 401 unless `Authorization: Bearer <token>` is sent and
    /// [`FaultServer::expire_auth`] has not been called; otherwise `then`.
    RequireBearer { token: String, then: Box<Fault> },
    /// `status` (403, 405, 501 …) to a HEAD, as signed object-store URLs
    /// and some servers answer; every other method gets `then`.
    RefuseHead { status: u16, then: Box<Fault> },
}

/// One request as the server saw it, redacted.
#[derive(Clone, Debug)]
pub struct LoggedRequest {
    /// The request's number on the server's [`Sequencer`].
    pub seq: u64,
    pub method: String,
    /// Path and query, redacted.
    pub route: String,
    /// Lower-case names, redacted values.
    pub headers: BTreeMap<String, String>,
    /// `None` when no response was sent (Hold, Reset).
    pub status: Option<u16>,
    /// The script step that answered.
    pub step: usize,
    pub sent_body_bytes: usize,
    /// The response was written as declared.
    pub completed: bool,
    /// The number taken on the [`Sequencer`] when the handler finished
    /// (after the last body byte, a close or a released hold); `None` while
    /// the response is still in flight. `[seq, end_seq]` is the interval
    /// the request was outstanding on the server (an addition to the #335
    /// contract).
    pub end_seq: Option<u64>,
}

type Hook = Box<dyn FnOnce() + Send>;

/// A shared, totally ordered event counter. The server numbers requests on
/// it, and subjects and harnesses mark their own events on it.
#[derive(Clone, Default)]
pub struct Sequencer(Arc<Mutex<SequencerState>>);

#[derive(Default)]
struct SequencerState {
    last: u64,
    marks: Vec<(u64, String)>,
    hooks: Vec<(String, Hook)>,
}

impl Sequencer {
    pub fn new() -> Self {
        Self::default()
    }

    /// The next number (the first is 1).
    pub fn next(&self) -> u64 {
        let mut state = self.0.lock().unwrap();
        state.last += 1;
        state.last
    }

    /// Take the next number and record it under `label`. Hooks registered
    /// for `label` with [`on_mark`](Self::on_mark) run before this returns.
    pub fn mark(&self, label: &str) -> u64 {
        let (n, hooks) = {
            let mut state = self.0.lock().unwrap();
            state.last += 1;
            let n = state.last;
            state.marks.push((n, label.to_string()));
            let (fire, keep): (Vec<_>, Vec<_>) =
                state.hooks.drain(..).partition(|(l, _)| l == label);
            state.hooks = keep;
            (n, fire)
        };
        for (_, hook) in hooks {
            hook();
        }
        n
    }

    pub fn marks(&self) -> Vec<(u64, String)> {
        self.0.lock().unwrap().marks.clone()
    }

    /// The number last handed out (0 before any).
    pub fn current(&self) -> u64 {
        self.0.lock().unwrap().last
    }

    /// Run `hook` once, the first time `label` is marked.
    pub fn on_mark(&self, label: &str, hook: Box<dyn FnOnce() + Send>) {
        self.0.lock().unwrap().hooks.push((label.to_string(), hook));
    }
}

struct Script {
    steps: Vec<Fault>,
    /// The route's request count when the script was set.
    base: usize,
}

#[derive(Default)]
struct State {
    routes: BTreeMap<String, Script>,
    hits: BTreeMap<String, usize>,
    hooks: BTreeMap<(String, usize), Hook>,
    requests: Vec<LoggedRequest>,
    secrets: Vec<String>,
    auth_expired: bool,
    /// Logged requests whose handler has not returned.
    open: usize,
}

struct Shared {
    state: Mutex<State>,
    changed: Condvar,
    seq: Sequencer,
    throttle: Option<Throttle>,
    stop: AtomicBool,
}

/// The fault server. See the module documentation.
pub struct FaultServer {
    address: SocketAddr,
    shared: Arc<Shared>,
    worker: Option<JoinHandle<()>>,
}

impl FaultServer {
    pub fn start() -> Self {
        Self::launch(None, Sequencer::new())
    }

    /// A server that numbers its requests on `seq`, so a second origin
    /// (a CDN a redirect points at) orders against the first server's
    /// requests and the subject's marks (an addition to the #335 contract).
    pub fn with_sequencer(seq: Sequencer) -> Self {
        Self::launch(None, seq)
    }

    pub fn with_throttle(t: Throttle) -> Self {
        assert!(t.chunk_bytes > 0, "a throttle writes at least one byte");
        Self::launch(Some(t), Sequencer::new())
    }

    fn launch(throttle: Option<Throttle>, seq: Sequencer) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind the fault server");
        listener.set_nonblocking(true).unwrap();
        let address = listener.local_addr().unwrap();
        let shared = Arc::new(Shared {
            state: Mutex::new(State::default()),
            changed: Condvar::new(),
            seq,
            throttle,
            stop: AtomicBool::new(false),
        });
        let accepting = shared.clone();
        let worker = std::thread::spawn(move || {
            let mut handlers: Vec<JoinHandle<()>> = Vec::new();
            while !accepting.stop.load(Ordering::Acquire) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        // At the limit, wait for a handler to finish rather
                        // than drop the connection: the subject sees a slow
                        // server, never a reset the log does not record.
                        loop {
                            let (done, live): (Vec<_>, Vec<_>) =
                                handlers.drain(..).partition(|h| h.is_finished());
                            for handle in done {
                                let _ = handle.join();
                            }
                            handlers = live;
                            if handlers.len() < MAX_HANDLERS
                                || accepting.stop.load(Ordering::Acquire)
                            {
                                break;
                            }
                            std::thread::sleep(Duration::from_millis(1));
                        }
                        if accepting.stop.load(Ordering::Acquire) {
                            break;
                        }
                        let shared = accepting.clone();
                        handlers.push(std::thread::spawn(move || serve(stream, &shared)));
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(2))
                    }
                    // A connection aborted before it was accepted, a signal,
                    // or descriptor exhaustion (EMFILE when several copies
                    // of a suite run at once) is transient: back off and
                    // keep listening instead of killing the server.
                    Err(_) => std::thread::sleep(Duration::from_millis(10)),
                }
            }
            for handle in handlers {
                let _ = handle.join();
            }
        });
        Self {
            address,
            shared,
            worker: Some(worker),
        }
    }

    /// `http://127.0.0.1:PORT`.
    pub fn base_url(&self) -> String {
        format!("http://{}", self.address)
    }

    /// The URL of `route` (a path with an optional query, starting with `/`).
    pub fn url(&self, route: &str) -> String {
        assert!(route.starts_with('/'), "a route starts with '/': {route}");
        format!("{}{route}", self.base_url())
    }

    /// Serve `resource` on `route` from now on. Bytes, ETag and
    /// Last-Modified change together, so a request sees either the old
    /// revision or the new one: the changed-asset case.
    pub fn set_resource(&self, route: &str, r: Resource) {
        self.script(route, vec![Fault::Ok(r)]);
    }

    /// Answer the route's next requests with `steps` in order; the last
    /// step repeats.
    pub fn script(&self, route: &str, steps: Vec<Fault>) {
        assert!(route.starts_with('/'), "a route starts with '/': {route}");
        assert!(!steps.is_empty(), "a script has at least one step");
        for step in &steps {
            validate(step);
        }
        install_script(&self.shared, route, steps);
    }

    /// Stop serving `route` (it answers 404).
    pub fn remove(&self, route: &str) {
        self.shared.state.lock().unwrap().routes.remove(route);
    }

    /// Make every [`Fault::RequireBearer`] answer 401 from now on.
    pub fn expire_auth(&self) {
        self.shared.state.lock().unwrap().auth_expired = true;
    }

    /// Redact `value` wherever it appears in the log from now on.
    pub fn register_secret(&self, value: &str) {
        assert!(!value.is_empty(), "an empty secret cannot be redacted");
        let mut state = self.shared.state.lock().unwrap();
        if !state.secrets.iter().any(|s| s == value) {
            state.secrets.push(value.to_string());
        }
    }

    /// Run `hook` when `route` receives its `nth` request (0-based, counted
    /// over the server's lifetime, HEAD requests excluded), after the
    /// request is numbered and before its script step is chosen or any
    /// header is written.
    pub fn on_request(&self, route: &str, nth: usize, hook: Box<dyn FnOnce() + Send>) {
        assert!(route.starts_with('/'), "a route starts with '/': {route}");
        self.shared
            .state
            .lock()
            .unwrap()
            .hooks
            .insert((route.to_string(), nth), hook);
    }

    pub fn requests(&self) -> Vec<LoggedRequest> {
        self.shared.state.lock().unwrap().requests.clone()
    }

    /// The logged requests for `route` (matched after redaction).
    pub fn requests_for(&self, route: &str) -> Vec<LoggedRequest> {
        let state = self.shared.state.lock().unwrap();
        let wanted = redact_url(route, &state.secrets);
        state
            .requests
            .iter()
            .filter(|r| r.route == wanted)
            .cloned()
            .collect()
    }

    /// Wait until `count` requests are logged, even if their responses are
    /// held. `false` on timeout.
    pub fn wait_for_requests(&self, count: usize, timeout: Duration) -> bool {
        self.wait_until(timeout, |state| state.requests.len() >= count)
    }

    /// Wait until every logged request's handler has returned, so its
    /// `completed` and `sent_body_bytes` are final. `false` on timeout.
    pub fn wait_idle(&self, timeout: Duration) -> bool {
        self.wait_until(timeout, |state| state.open == 0)
    }

    /// Wait until a response on `route` has written at least `bytes` of
    /// its body (a [`Fault::PauseBody`] reaching its pause). `false` on
    /// timeout.
    pub fn wait_for_sent(&self, route: &str, bytes: usize, timeout: Duration) -> bool {
        let wanted = {
            let state = self.shared.state.lock().unwrap();
            redact_url(route, &state.secrets)
        };
        self.wait_until(timeout, |state| {
            state
                .requests
                .iter()
                .any(|r| r.route == wanted && r.sent_body_bytes >= bytes)
        })
    }

    fn wait_until(&self, timeout: Duration, done: impl Fn(&State) -> bool) -> bool {
        let deadline = Instant::now() + timeout;
        let mut state = self.shared.state.lock().unwrap();
        while !done(&state) {
            let Some(left) = deadline.checked_duration_since(Instant::now()) else {
                return false;
            };
            state = self.shared.changed.wait_timeout(state, left).unwrap().0;
        }
        true
    }

    /// The sequencer requests are numbered on.
    pub fn sequencer(&self) -> Sequencer {
        self.shared.seq.clone()
    }

    pub fn throttle(&self) -> Option<Throttle> {
        self.shared.throttle
    }

    /// The registered secrets, for the conformance harness's leak checks.
    pub(crate) fn secrets(&self) -> Vec<String> {
        self.shared.state.lock().unwrap().secrets.clone()
    }

    /// The route's current script.
    pub(crate) fn script_of(&self, route: &str) -> Option<Vec<Fault>> {
        let state = self.shared.state.lock().unwrap();
        state.routes.get(route).map(|s| s.steps.clone())
    }

    /// A poll that turns true once a response on `route` has written at
    /// least `bytes` of its body, for helper threads.
    pub(crate) fn watch_sent(&self, route: &str, bytes: usize) -> Box<dyn Fn() -> bool + Send> {
        let shared = self.shared.clone();
        let wanted = redact_url(route, &self.secrets());
        Box::new(move || {
            shared
                .state
                .lock()
                .unwrap()
                .requests
                .iter()
                .any(|r| r.route == wanted && r.sent_body_bytes >= bytes)
        })
    }

    /// A hook that expires auth, for [`on_request`](Self::on_request).
    pub(crate) fn expire_auth_hook(&self) -> Hook {
        let shared = self.shared.clone();
        Box::new(move || shared.state.lock().unwrap().auth_expired = true)
    }
}

impl Drop for FaultServer {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn install_script(shared: &Shared, route: &str, steps: Vec<Fault>) {
    let mut state = shared.state.lock().unwrap();
    let base = state.hits.get(route).copied().unwrap_or(0);
    state
        .routes
        .insert(route.to_string(), Script { steps, base });
}

fn validate(fault: &Fault) {
    match fault {
        Fault::Redirect { code, location } => {
            assert!(matches!(code, 301 | 302 | 307 | 308), "redirect {code}");
            assert!(!location.contains(['\r', '\n']));
        }
        Fault::Status { code, headers, .. } => {
            assert!((100..=599).contains(code), "status {code}");
            assert!(
                headers
                    .iter()
                    .all(|(k, v)| !k.contains(['\r', '\n', ':']) && !v.contains(['\r', '\n']))
            );
        }
        Fault::RequireBearer { token, then } => {
            assert!(!token.is_empty() && !token.contains(['\r', '\n']));
            validate(then);
        }
        Fault::RefuseHead { status, then } => {
            assert!((400..=599).contains(status), "status {status}");
            validate(then);
        }
        _ => {}
    }
}

/// What a handler does once the fault is resolved.
enum Reply {
    Respond {
        status: u16,
        headers: Vec<(String, String)>,
        body: Arc<Vec<u8>>,
        range: Range<usize>,
        /// `Content-Length`, when sent.
        length: Option<usize>,
        /// Close after this many body bytes.
        truncate_after: Option<usize>,
        /// Wait on the gate after this many body bytes.
        pause: Option<(usize, Gate)>,
    },
    Hold(Gate),
    Reset,
}

impl Reply {
    fn simple(status: u16, headers: Vec<(String, String)>, body: Vec<u8>) -> Self {
        let len = body.len();
        Reply::Respond {
            status,
            headers,
            body: Arc::new(body),
            range: 0..len,
            length: Some(len),
            truncate_after: None,
            pause: None,
        }
    }

    fn status(&self) -> Option<u16> {
        match self {
            Reply::Respond { status, .. } => Some(*status),
            Reply::Hold(_) | Reply::Reset => None,
        }
    }
}

struct Request {
    method: String,
    route: String,
    headers: BTreeMap<String, String>,
}

fn read_request(stream: &mut TcpStream) -> Option<Request> {
    let mut bytes = Vec::new();
    let mut buffer = [0; 1024];
    while bytes.len() < MAX_HEADER_BYTES && !bytes.windows(4).any(|w| w == b"\r\n\r\n") {
        let n = stream.read(&mut buffer).ok()?;
        if n == 0 {
            return None;
        }
        bytes.extend_from_slice(&buffer[..n]);
    }
    let end = bytes.windows(4).position(|w| w == b"\r\n\r\n")?;
    let text = String::from_utf8_lossy(&bytes[..end]);
    let mut lines = text.split("\r\n");
    let mut first = lines.next()?.split_whitespace();
    let method = first.next()?.to_string();
    let target = first.next()?;
    // Absolute-form targets (`http://host/path`) name the same route.
    let route = match target.strip_prefix("http://") {
        Some(rest) => rest.find('/').map_or("/".to_string(), |i| rest[i..].into()),
        None => target.to_string(),
    };
    let headers = lines
        .filter_map(|line| line.split_once(':'))
        .map(|(key, value)| (key.trim().to_ascii_lowercase(), value.trim().to_string()))
        .collect();
    Some(Request {
        method,
        route,
        headers,
    })
}

fn serve(mut stream: TcpStream, shared: &Shared) {
    // Accepted sockets can inherit the listener's nonblocking mode on macOS;
    // a gap between header fragments would otherwise end a valid request.
    if stream.set_nonblocking(false).is_err() {
        return;
    }
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
    let Some(request) = read_request(&mut stream) else {
        return;
    };
    let seq = shared.seq.next();
    let (nth, hook) = {
        let mut state = shared.state.lock().unwrap();
        let hits = state.hits.entry(request.route.clone()).or_insert(0);
        let nth = *hits;
        // A HEAD (a client learning the size first) peeks at the step the
        // next GET gets, without using it up or firing its hook.
        if request.method.eq_ignore_ascii_case("HEAD") {
            (nth, None)
        } else {
            *hits += 1;
            let hook = state.hooks.remove(&(request.route.clone(), nth));
            (nth, hook)
        }
    };
    if let Some(hook) = hook {
        hook();
    }
    let (reply, index) = {
        let mut state = shared.state.lock().unwrap();
        let (fault, step) = match state.routes.get(&request.route) {
            Some(script) => {
                // A script set while this request was between the two
                // locks (from its own hook or another thread) has a base
                // past `nth`: the request gets the new script's first step.
                let step = nth.saturating_sub(script.base).min(script.steps.len() - 1);
                (Some(script.steps[step].clone()), step)
            }
            None => (None, 0),
        };
        let reply = resolve(fault, &request, state.auth_expired);
        let mut headers = request.headers.clone();
        redact_headers(&mut headers, &state.secrets);
        let logged = LoggedRequest {
            seq,
            method: request.method.clone(),
            route: redact_url(&request.route, &state.secrets),
            headers,
            status: reply.status(),
            step,
            sent_body_bytes: 0,
            completed: false,
            end_seq: None,
        };
        state.requests.push(logged);
        state.open += 1;
        shared.changed.notify_all();
        (reply, state.requests.len() - 1)
    };
    let mut end = None;
    let completed = respond(&mut stream, reply, &request.method, shared, index, &mut end);
    let end = end.unwrap_or_else(|| shared.seq.next());
    drop(stream);
    let mut state = shared.state.lock().unwrap();
    state.requests[index].completed = completed;
    state.requests[index].end_seq = Some(end);
    state.open -= 1;
    shared.changed.notify_all();
}

/// Unwrap auth and turn the fault into a reply for this request.
fn resolve(fault: Option<Fault>, request: &Request, auth_expired: bool) -> Reply {
    let mut fault = match fault {
        Some(fault) => fault,
        None => return Reply::simple(404, Vec::new(), b"no such route".to_vec()),
    };
    loop {
        match fault {
            Fault::RequireBearer { token, then } => {
                let sent = request.headers.get("authorization");
                if auth_expired || sent.is_none_or(|v| *v != format!("Bearer {token}")) {
                    return Reply::simple(
                        401,
                        vec![(
                            "WWW-Authenticate".into(),
                            "Bearer realm=\"fixture\", error=\"invalid_token\"".into(),
                        )],
                        Vec::new(),
                    );
                }
                fault = *then;
            }
            Fault::RefuseHead { status, then } => {
                if request.method.eq_ignore_ascii_case("HEAD") {
                    return Reply::simple(status, Vec::new(), Vec::new());
                }
                fault = *then;
            }
            Fault::Ok(resource) => return ok_reply(&resource, request),
            Fault::Status {
                code,
                body,
                headers,
            } => return Reply::simple(code, headers, body),
            Fault::RateLimited { retry_after_s } => {
                return Reply::simple(
                    429,
                    vec![("Retry-After".into(), retry_after_s.to_string())],
                    Vec::new(),
                );
            }
            Fault::Redirect { code, location } => {
                return Reply::simple(code, vec![("Location".into(), location)], Vec::new());
            }
            Fault::Truncate {
                resource,
                after_bytes,
            } => {
                let len = resource.bytes.len();
                return Reply::Respond {
                    status: 200,
                    headers: resource_headers(&resource),
                    body: resource.bytes.clone(),
                    range: 0..len,
                    length: Some(len),
                    truncate_after: Some(after_bytes.min(len)),
                    pause: None,
                };
            }
            Fault::Malformed { mime, body } => {
                return Reply::simple(200, vec![("Content-Type".into(), mime.into())], body);
            }
            Fault::Hold(gate) => return Reply::Hold(gate),
            Fault::PauseBody {
                resource,
                after_bytes,
                gate,
            } => {
                let mut reply = ok_reply(&resource, request);
                if let Reply::Respond { pause, .. } = &mut reply {
                    *pause = Some((after_bytes, gate));
                }
                return reply;
            }
            Fault::Reset => return Reply::Reset,
        }
    }
}

fn resource_headers(resource: &Resource) -> Vec<(String, String)> {
    let mut headers = vec![
        ("Content-Type".to_string(), resource.mime.to_string()),
        ("Accept-Ranges".to_string(), "bytes".to_string()),
    ];
    if let Some(etag) = &resource.etag {
        headers.push(("ETag".into(), etag.clone()));
    }
    if let Some(modified) = &resource.last_modified {
        headers.push(("Last-Modified".into(), modified.clone()));
    }
    headers
}

/// An entity tag list (`"a", W/"b"`) contains `etag` (weak comparison).
fn etag_listed(list: &str, etag: &str) -> bool {
    let bare = |t: &str| t.trim().trim_start_matches("W/").to_string();
    list.split(',').any(|t| bare(t) == bare(etag))
}

/// HTTP semantics for a steady resource: preconditions, then ranges.
fn ok_reply(resource: &Resource, request: &Request) -> Reply {
    let len = resource.bytes.len();
    let mut headers = resource_headers(resource);
    let etag = resource.etag.as_deref();
    let modified = resource.last_modified.as_deref();
    let h = |name: &str| request.headers.get(name).map(String::as_str);
    let empty = |status, headers| Reply::Respond {
        status,
        headers,
        body: Arc::new(Vec::new()),
        range: 0..0,
        length: Some(0),
        truncate_after: None,
        pause: None,
    };
    if let Some(wanted) = h("if-match")
        && wanted != "*"
        // If-Match uses strong comparison: a weak tag never matches.
        && etag.is_none_or(|e| e.starts_with("W/") || !wanted.split(',').any(|t| t.trim() == e))
    {
        return empty(412, Vec::new());
    }
    let not_modified = match h("if-none-match") {
        Some(list) => list == "*" || etag.is_some_and(|e| etag_listed(list, e)),
        // Dates compare as exact strings: fixtures use one IMF-fixdate form.
        None => h("if-modified-since").is_some_and(|since| modified == Some(since)),
    };
    if not_modified {
        return empty(304, headers);
    }
    let mut status = 200;
    let mut range = 0..len;
    if let Some(value) = h("range") {
        let current = match h("if-range") {
            None => true,
            Some(v) if v.starts_with('"') => etag == Some(v),
            Some(v) => modified == Some(v),
        };
        if current {
            match byte_range(value, len) {
                Some(requested) => {
                    headers.push((
                        "Content-Range".into(),
                        format!("bytes {}-{}/{len}", requested.start, requested.end - 1),
                    ));
                    range = requested;
                    status = 206;
                }
                None => {
                    headers.push(("Content-Range".into(), format!("bytes */{len}")));
                    return empty(416, headers);
                }
            }
        }
    }
    let length = (resource.content_length || status == 206).then_some(range.len());
    Reply::Respond {
        status,
        headers,
        body: resource.bytes.clone(),
        range,
        length,
        truncate_after: None,
        pause: None,
    }
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        204 => "No Content",
        206 => "Partial Content",
        301 => "Moved Permanently",
        302 => "Found",
        304 => "Not Modified",
        307 => "Temporary Redirect",
        308 => "Permanent Redirect",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        412 => "Precondition Failed",
        416 => "Range Not Satisfiable",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        504 => "Gateway Timeout",
        _ => "Fixture Status",
    }
}

/// Write the reply; `true` when it was written as declared.
///
/// `end_seq` gets the request's end number just before the response's last
/// byte (or its close) leaves, so a client can never hold the whole
/// response while its request still looks outstanding on the sequencer.
fn respond(
    stream: &mut TcpStream,
    reply: Reply,
    method: &str,
    shared: &Shared,
    index: usize,
    end_seq: &mut Option<u64>,
) -> bool {
    let mut finish = || {
        if end_seq.is_none() {
            *end_seq = Some(shared.seq.next());
        }
    };
    let (status, headers, body, range, length, truncate_after, pause) = match reply {
        Reply::Reset => {
            finish();
            return false;
        }
        Reply::Hold(gate) => {
            gate.wait(&shared.stop);
            finish();
            return false;
        }
        Reply::Respond {
            status,
            headers,
            body,
            range,
            length,
            truncate_after,
            pause,
        } => (status, headers, body, range, length, truncate_after, pause),
    };
    let mut head = format!(
        "HTTP/1.1 {status} {}\r\nConnection: close\r\nCache-Control: no-store\r\n",
        reason(status)
    );
    if let Some(length) = length {
        head.push_str(&format!("Content-Length: {length}\r\n"));
    }
    for (key, value) in &headers {
        head.push_str(&format!("{key}: {value}\r\n"));
    }
    head.push_str("\r\n");
    let no_body = method == "HEAD" || matches!(status, 204 | 304);
    let body = &body[range];
    let limit = truncate_after.unwrap_or(body.len()).min(body.len());
    if no_body || (limit == 0 && pause.is_none()) {
        finish();
    }
    if stream.write_all(head.as_bytes()).is_err() {
        return false;
    }
    if no_body {
        return true;
    }
    let chunk = shared.throttle.map_or(16 * 1024, |t| t.chunk_bytes);
    let mut sent = 0;
    let mut paused = pause;
    while sent < limit {
        if shared.stop.load(Ordering::Acquire) {
            return false;
        }
        if let Some((at, gate)) = &paused
            && sent >= *at
        {
            if !gate.wait(&shared.stop) {
                return false;
            }
            paused = None;
        }
        let mut end = (sent + chunk).min(limit);
        if let Some((at, _)) = &paused
            && *at > sent
        {
            end = end.min(*at);
        }
        if end == limit && paused.is_none() {
            finish();
        }
        if stream.write_all(&body[sent..end]).is_err() {
            return false;
        }
        let _ = stream.flush();
        sent = end;
        {
            let mut state = shared.state.lock().unwrap();
            state.requests[index].sent_body_bytes = sent;
            shared.changed.notify_all();
        }
        if let Some(t) = shared.throttle
            && sent < limit
            && !t.per_chunk.is_zero()
        {
            std::thread::sleep(t.per_chunk);
        }
    }
    if let Some((at, gate)) = paused
        && sent >= at
    {
        let released = gate.wait(&shared.stop);
        finish();
        if !released {
            return false;
        }
    }
    if truncate_after.is_some_and(|t| t < body.len()) {
        let _ = stream.shutdown(std::net::Shutdown::Both);
        return false;
    }
    true
}

/// `bytes=a-b`, `bytes=a-` or `bytes=-n` against `length`; `None` when
/// unsatisfiable or a multi-range.
fn byte_range(value: &str, length: usize) -> Option<Range<usize>> {
    let (start, end) = value.trim().strip_prefix("bytes=")?.split_once('-')?;
    if length == 0 || end.contains(',') {
        return None;
    }
    if start.is_empty() {
        let suffix = end.parse::<usize>().ok()?;
        return (suffix > 0).then_some(length.saturating_sub(suffix)..length);
    }
    let start = start.parse::<usize>().ok()?;
    let end = if end.is_empty() {
        length
    } else {
        end.parse::<usize>().ok()?.saturating_add(1).min(length)
    };
    (start < end && start < length).then_some(start..end)
}

pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::redact::{REDACTED, assert_absent};

    struct Response {
        status: u16,
        headers: BTreeMap<String, String>,
        body: Vec<u8>,
    }

    fn connect(server: &FaultServer) -> TcpStream {
        let stream = TcpStream::connect(server.address).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        stream
    }

    /// Everything the server sent before closing, unparsed.
    fn raw(server: &FaultServer, method: &str, route: &str, headers: &str) -> Vec<u8> {
        let mut stream = connect(server);
        write!(
            stream,
            "{method} {route} HTTP/1.1\r\nHost: fixture\r\n{headers}\r\n"
        )
        .unwrap();
        let mut bytes = Vec::new();
        let _ = stream.read_to_end(&mut bytes);
        bytes
    }

    fn parse(bytes: &[u8]) -> Response {
        let end = bytes
            .windows(4)
            .position(|w| w == b"\r\n\r\n")
            .expect("a response head");
        let head = String::from_utf8_lossy(&bytes[..end]);
        let mut lines = head.split("\r\n");
        let status = lines.next().unwrap().split_whitespace().nth(1).unwrap();
        Response {
            status: status.parse().unwrap(),
            headers: lines
                .filter_map(|l| l.split_once(':'))
                .map(|(k, v)| (k.to_ascii_lowercase(), v.trim().to_string()))
                .collect(),
            body: bytes[end + 4..].to_vec(),
        }
    }

    fn get(server: &FaultServer, route: &str, headers: &str) -> Response {
        parse(&raw(server, "GET", route, headers))
    }

    fn resource(bytes: &[u8], etag: &str) -> Resource {
        Resource::new(bytes.to_vec(), etag, "application/octet-stream")
    }

    #[test]
    fn ok_serves_ranges_head_and_conditional_requests() {
        let server = FaultServer::start();
        server.set_resource("/a.bin", resource(b"abcdefgh", "\"one\""));
        let full = get(&server, "/a.bin", "");
        assert_eq!((full.status, full.body.as_slice()), (200, &b"abcdefgh"[..]));
        assert_eq!(full.headers["etag"], "\"one\"");
        assert_eq!(full.headers["content-length"], "8");
        assert_eq!(full.headers["last-modified"], DEFAULT_LAST_MODIFIED);

        let part = get(&server, "/a.bin", "Range: bytes=2-4\r\n");
        assert_eq!((part.status, part.body.as_slice()), (206, &b"cde"[..]));
        assert_eq!(part.headers["content-range"], "bytes 2-4/8");
        assert_eq!(get(&server, "/a.bin", "Range: bytes=-2\r\n").body, b"gh");
        assert_eq!(get(&server, "/a.bin", "Range: bytes=20-\r\n").status, 416);

        let head = parse(&raw(&server, "HEAD", "/a.bin", ""));
        assert_eq!((head.status, head.body.len()), (200, 0));
        assert_eq!(head.headers["content-length"], "8");

        assert_eq!(
            get(&server, "/a.bin", "If-None-Match: \"zero\", \"one\"\r\n").status,
            304
        );
        let since = format!("If-Modified-Since: {DEFAULT_LAST_MODIFIED}\r\n");
        assert_eq!(get(&server, "/a.bin", &since).status, 304);
        assert_eq!(get(&server, "/a.bin", "If-Match: \"two\"\r\n").status, 412);
        assert_eq!(get(&server, "/a.bin", "If-Match: \"one\"\r\n").status, 200);
        let resumed = get(
            &server,
            "/a.bin",
            "Range: bytes=4-\r\nIf-Range: \"one\"\r\n",
        );
        assert_eq!(
            (resumed.status, resumed.body.as_slice()),
            (206, &b"efgh"[..])
        );

        // A changed asset: bytes and validators move together.
        server.set_resource(
            "/a.bin",
            resource(b"ABCDEFGH", "\"two\"").with_last_modified("Thu, 02 Jan 2020 00:00:00 GMT"),
        );
        let stale = get(
            &server,
            "/a.bin",
            "Range: bytes=4-\r\nIf-Range: \"one\"\r\n",
        );
        assert_eq!(
            (stale.status, stale.body.as_slice()),
            (200, &b"ABCDEFGH"[..])
        );
        assert_eq!(stale.headers["etag"], "\"two\"");
        assert_eq!(get(&server, "/a.bin", "If-Match: \"one\"\r\n").status, 412);
        assert_eq!(get(&server, "/a.bin", &since).status, 200);
        let statuses: Vec<_> = server.requests().iter().map(|r| r.status).collect();
        assert_eq!(statuses.len(), 13);
        assert!(server.requests().iter().all(|r| r.completed));
    }

    #[test]
    fn unknown_size_omits_content_length_and_ends_at_close() {
        let server = FaultServer::start();
        server.set_resource(
            "/unknown",
            resource(b"payload", "\"u\"").without_content_length(),
        );
        let head = parse(&raw(&server, "HEAD", "/unknown", ""));
        assert!(!head.headers.contains_key("content-length"));
        let body = get(&server, "/unknown", "");
        assert!(!body.headers.contains_key("content-length"));
        assert_eq!(body.body, b"payload");
    }

    #[test]
    fn scripts_step_through_and_repeat_the_last_step() {
        let server = FaultServer::start();
        server.script(
            "/items?page=1",
            vec![
                Fault::Status {
                    code: 500,
                    body: b"oops".to_vec(),
                    headers: vec![("X-Fixture".into(), "yes".into())],
                },
                Fault::RateLimited { retry_after_s: 7 },
                Fault::Ok(resource(b"page", "\"p\"")),
            ],
        );
        let first = get(&server, "/items?page=1", "");
        assert_eq!((first.status, first.body.as_slice()), (500, &b"oops"[..]));
        assert_eq!(first.headers["x-fixture"], "yes");
        let limited = get(&server, "/items?page=1", "");
        assert_eq!(limited.status, 429);
        assert_eq!(limited.headers["retry-after"], "7");
        assert_eq!(get(&server, "/items?page=1", "").body, b"page");
        assert_eq!(get(&server, "/items?page=1", "").body, b"page");
        let steps: Vec<_> = server
            .requests_for("/items?page=1")
            .iter()
            .map(|r| (r.step, r.status))
            .collect();
        assert_eq!(
            steps,
            [
                (0, Some(500)),
                (1, Some(429)),
                (2, Some(200)),
                (2, Some(200))
            ]
        );
        // A different query is a different route.
        assert_eq!(get(&server, "/items?page=2", "").status, 404);
        // A new script starts at its first step.
        server.script("/items?page=1", vec![Fault::Reset]);
        assert!(raw(&server, "GET", "/items?page=1", "").is_empty());
        server.remove("/items?page=1");
        assert_eq!(get(&server, "/items?page=1", "").status, 404);
    }

    #[test]
    fn head_requests_do_not_use_up_script_steps() {
        let server = FaultServer::start();
        let gate = Gate::new();
        let paused = resource(b"0123456789", "\"p\"");
        server.script(
            "/asset",
            vec![
                Fault::PauseBody {
                    resource: paused.clone(),
                    after_bytes: 5,
                    gate: gate.clone(),
                },
                Fault::Ok(resource(b"after", "\"a\"")),
            ],
        );
        let fired = Arc::new(AtomicBool::new(false));
        let flag = fired.clone();
        server.on_request(
            "/asset",
            0,
            Box::new(move || flag.store(true, Ordering::Release)),
        );
        // HEAD sees the step the GET will get, headers only, and neither
        // uses it nor fires the GET's hook.
        let head = parse(&raw(&server, "HEAD", "/asset", ""));
        assert_eq!(head.headers["etag"], "\"p\"");
        assert!(head.body.is_empty());
        assert!(!fired.load(Ordering::Acquire));
        let mut stream = connect(&server);
        stream
            .write_all(b"GET /asset HTTP/1.1\r\nHost: fixture\r\n\r\n")
            .unwrap();
        assert!(server.wait_for_sent("/asset", 5, Duration::from_secs(2)));
        assert!(fired.load(Ordering::Acquire));
        gate.release();
        let mut bytes = Vec::new();
        stream.read_to_end(&mut bytes).unwrap();
        assert_eq!(parse(&bytes).body, b"0123456789");
        assert_eq!(get(&server, "/asset", "").body, b"after");
        let steps: Vec<_> = server
            .requests_for("/asset")
            .iter()
            .map(|r| (r.method.clone(), r.step))
            .collect();
        assert_eq!(
            steps,
            [("HEAD".into(), 0), ("GET".into(), 0), ("GET".into(), 1)]
        );
    }

    #[test]
    fn connections_past_the_handler_limit_wait_and_are_logged() {
        let server = FaultServer::start();
        let gate = Gate::new();
        server.script("/held", vec![Fault::Hold(gate.clone())]);
        let streams: Vec<TcpStream> = (0..MAX_HANDLERS + 3)
            .map(|_| {
                let mut stream = connect(&server);
                stream
                    .write_all(b"GET /held HTTP/1.1\r\nHost: fixture\r\n\r\n")
                    .unwrap();
                stream
            })
            .collect();
        assert!(server.wait_for_requests(MAX_HANDLERS, Duration::from_secs(5)));
        // The extra connections wait for a handler instead of being reset.
        assert!(!server.wait_for_requests(MAX_HANDLERS + 1, Duration::from_millis(100)));
        gate.release();
        assert!(server.wait_for_requests(MAX_HANDLERS + 3, Duration::from_secs(5)));
        assert!(server.wait_idle(Duration::from_secs(5)));
        assert!(server.requests().iter().all(|r| r.route == "/held"));
        drop(streams);
    }

    #[test]
    fn redirects_carry_their_location() {
        let server = FaultServer::start();
        server.script(
            "/old",
            vec![Fault::Redirect {
                code: 307,
                location: "/new".into(),
            }],
        );
        let reply = get(&server, "/old", "");
        assert_eq!(reply.status, 307);
        assert_eq!(reply.headers["location"], "/new");
    }

    #[test]
    fn truncate_declares_the_full_length_then_closes() {
        let server = FaultServer::start();
        server.script(
            "/t",
            vec![Fault::Truncate {
                resource: resource(b"0123456789", "\"t\""),
                after_bytes: 4,
            }],
        );
        // A range request still gets the truncated full body.
        let reply = get(&server, "/t", "Range: bytes=4-\r\n");
        assert_eq!(reply.status, 200);
        assert_eq!(reply.headers["content-length"], "10");
        assert_eq!(reply.body, b"0123");
        let logged = &server.requests()[0];
        assert_eq!((logged.sent_body_bytes, logged.completed), (4, false));
    }

    #[test]
    fn malformed_is_a_success_with_an_undecodable_body() {
        let server = FaultServer::start();
        server.script(
            "/page",
            vec![Fault::Malformed {
                mime: "application/geo+json",
                body: b"{\"type\":\"FeatureCollection\",\"features\":[".to_vec(),
            }],
        );
        let reply = get(&server, "/page", "");
        assert_eq!(reply.status, 200);
        assert_eq!(reply.headers["content-type"], "application/geo+json");
        assert!(serde_json::from_slice::<serde_json::Value>(&reply.body).is_err());
    }

    #[test]
    fn hold_sends_nothing_until_released_then_closes() {
        let server = FaultServer::start();
        let gate = Gate::new();
        server.script("/slow", vec![Fault::Hold(gate.clone())]);
        let mut stream = connect(&server);
        stream
            .set_read_timeout(Some(Duration::from_millis(100)))
            .unwrap();
        stream
            .write_all(b"GET /slow HTTP/1.1\r\nHost: fixture\r\n\r\n")
            .unwrap();
        assert!(server.wait_for_requests(1, Duration::from_secs(2)));
        let waiting = stream.read(&mut [0; 1]);
        assert!(
            matches!(&waiting, Err(e) if matches!(
                e.kind(),
                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
            )),
            "a held response sends nothing: {waiting:?}"
        );
        gate.release();
        stream
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut rest = Vec::new();
        stream.read_to_end(&mut rest).unwrap();
        assert!(rest.is_empty());
        assert!(
            server.wait_until(Duration::from_secs(2), |s| s.requests[0].status.is_none()
                && !s.requests[0].completed)
        );
    }

    #[test]
    fn pause_body_stops_after_n_bytes_until_released() {
        let server = FaultServer::start();
        let gate = Gate::new();
        server.script(
            "/big",
            vec![Fault::PauseBody {
                resource: resource(b"0123456789", "\"b\""),
                after_bytes: 6,
                gate: gate.clone(),
            }],
        );
        let worker = {
            let url = server.address;
            std::thread::spawn(move || {
                let mut stream = TcpStream::connect(url).unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                stream
                    .write_all(b"GET /big HTTP/1.1\r\nHost: fixture\r\n\r\n")
                    .unwrap();
                let mut bytes = Vec::new();
                stream.read_to_end(&mut bytes).unwrap();
                bytes
            })
        };
        assert!(server.wait_for_sent("/big", 6, Duration::from_secs(2)));
        let logged = &server.requests()[0];
        assert_eq!((logged.sent_body_bytes, logged.completed), (6, false));
        gate.release();
        let reply = parse(&worker.join().unwrap());
        assert_eq!(reply.body, b"0123456789");
    }

    #[test]
    fn reset_closes_without_a_response() {
        let server = FaultServer::start();
        server.script("/r", vec![Fault::Reset]);
        assert!(raw(&server, "GET", "/r", "").is_empty());
        let logged = &server.requests()[0];
        assert_eq!((logged.status, logged.completed), (None, false));
    }

    #[test]
    fn bearer_routes_refuse_wrong_tokens_and_expire() {
        let server = FaultServer::start();
        server.register_secret("tok-123");
        server.script(
            "/private",
            vec![Fault::RequireBearer {
                token: "tok-123".into(),
                then: Box::new(Fault::Ok(resource(b"ok", "\"p\""))),
            }],
        );
        let none = get(&server, "/private", "");
        assert_eq!(none.status, 401);
        assert!(none.headers["www-authenticate"].starts_with("Bearer"));
        assert_eq!(
            get(&server, "/private", "Authorization: Bearer nope\r\n").status,
            401
        );
        let ok = get(&server, "/private", "Authorization: Bearer tok-123\r\n");
        assert_eq!((ok.status, ok.body.as_slice()), (200, &b"ok"[..]));
        server.expire_auth();
        assert_eq!(
            get(&server, "/private", "Authorization: Bearer tok-123\r\n").status,
            401
        );
        assert!(
            server
                .requests()
                .iter()
                .filter_map(|r| r.headers.get("authorization"))
                .all(|v| v == REDACTED)
        );
    }

    #[test]
    fn on_request_hooks_fire_before_headers_and_order_on_the_sequencer() {
        let server = FaultServer::start();
        let seq = server.sequencer();
        server.set_resource("/h", resource(b"x", "\"h\""));
        let fired = Arc::new(AtomicBool::new(false));
        let (flag, marks) = (fired.clone(), seq.clone());
        server.on_request(
            "/h",
            1,
            Box::new(move || {
                flag.store(true, Ordering::Release);
                marks.mark("hook");
            }),
        );
        seq.mark("before");
        get(&server, "/h", "");
        assert!(
            !fired.load(Ordering::Acquire),
            "the hook is for the 2nd request"
        );
        let reply = get(&server, "/h", "");
        assert!(fired.load(Ordering::Acquire));
        assert_eq!(reply.status, 200);
        seq.mark("after");
        let requests = server.requests();
        let marks = seq.marks();
        let at = |label: &str| marks.iter().find(|(_, l)| l == label).unwrap().0;
        assert!(at("before") < requests[0].seq);
        assert!(requests[0].seq < requests[1].seq);
        assert!(requests[1].seq < at("hook") && at("hook") < at("after"));
        // A hook can expire auth for the request it fires on.
        server.script(
            "/p",
            vec![Fault::RequireBearer {
                token: "t".into(),
                then: Box::new(Fault::Ok(resource(b"p", "\"p\""))),
            }],
        );
        server.on_request("/p", 0, server.expire_auth_hook());
        assert_eq!(
            get(&server, "/p", "Authorization: Bearer t\r\n").status,
            401
        );
        // Marks fire registered hooks once.
        let count = Arc::new(Mutex::new(0));
        let c = count.clone();
        seq.on_mark("stage:download", Box::new(move || *c.lock().unwrap() += 1));
        seq.mark("stage:download");
        seq.mark("stage:download");
        assert_eq!(*count.lock().unwrap(), 1);
    }

    #[test]
    fn requests_end_on_the_sequencer_after_their_last_body_byte() {
        let server = FaultServer::start();
        let seq = server.sequencer();
        server.set_resource("/a", resource(b"abc", "\"a\""));
        get(&server, "/a", "");
        assert!(server.wait_idle(Duration::from_secs(2)));
        let first = server.requests()[0].clone();
        assert!(
            first.end_seq.is_some_and(|end| end > first.seq),
            "{first:?}"
        );
        // A paused body is still outstanding: a mark taken now falls
        // inside the request's [seq, end_seq].
        let gate = Gate::new();
        server.script(
            "/p",
            vec![Fault::PauseBody {
                resource: resource(b"0123456789", "\"p\""),
                after_bytes: 4,
                gate: gate.clone(),
            }],
        );
        let address = server.address;
        let client = std::thread::spawn(move || {
            let mut stream = TcpStream::connect(address).unwrap();
            write!(stream, "GET /p HTTP/1.1\r\nHost: f\r\n\r\n").unwrap();
            let mut bytes = Vec::new();
            stream.read_to_end(&mut bytes).unwrap();
            bytes
        });
        assert!(server.wait_for_sent("/p", 4, Duration::from_secs(2)));
        let during = seq.mark("during");
        assert_eq!(server.requests_for("/p")[0].end_seq, None);
        gate.release();
        assert!(client.join().unwrap().ends_with(b"0123456789"));
        assert!(server.wait_idle(Duration::from_secs(2)));
        let paused = &server.requests_for("/p")[0];
        assert!(paused.seq < during && paused.end_seq.is_some_and(|end| end > during));
        assert!(paused.completed);
    }

    #[test]
    fn a_script_replaced_while_a_request_is_in_flight_answers_its_first_step() {
        // The hook runs between numbering the request and choosing its
        // step; replacing the script there sets its base past the request.
        let server = FaultServer::start();
        server.set_resource("/r", resource(b"old", "\"old\""));
        let shared = server.shared.clone();
        server.on_request(
            "/r",
            0,
            Box::new(move || {
                install_script(&shared, "/r", vec![Fault::Ok(resource(b"new", "\"new\""))])
            }),
        );
        let reply = get(&server, "/r", "");
        assert_eq!((reply.status, reply.body.as_slice()), (200, &b"new"[..]));
        assert!(server.wait_idle(Duration::from_secs(2)));
        assert_eq!(server.requests()[0].step, 0);
        assert_eq!(get(&server, "/r", "").body, b"new");
    }

    #[test]
    fn the_log_never_holds_a_raw_secret() {
        let server = FaultServer::start();
        let secret = "sk_live_7f3a9b";
        server.register_secret(secret);
        server.set_resource("/data", resource(b"d", "\"d\""));
        let route = format!("/data?api_key={secret}&token=plain&page=1");
        server.set_resource(&route, resource(b"q", "\"q\""));
        let path = format!("/signed/{secret}/file.tif");
        get(
            &server,
            &route,
            &format!("Authorization: Bearer {secret}\r\n"),
        );
        get(
            &server,
            "/data",
            &format!("X-Api-Key: {secret}\r\nCookie: s={secret}\r\nUser-Agent: c/{secret}\r\n"),
        );
        get(
            &server,
            &path,
            &format!("Proxy-Authorization: Basic {secret}\r\n"),
        );
        let log = format!("{:?}", server.requests());
        assert_absent(&log, &[secret]);
        assert!(
            !log.contains("plain"),
            "token-named query values are redacted"
        );
        assert!(log.contains(REDACTED));
        assert!(log.contains("page=1"));
        assert_eq!(server.requests_for(&route).len(), 1);
        assert_eq!(server.requests_for(&path).len(), 1);
        assert_eq!(server.requests()[1].headers["user-agent"], "c/<redacted>");
    }

    #[test]
    fn drop_unblocks_held_and_paused_workers() {
        let server = FaultServer::start();
        server.script("/hold", vec![Fault::Hold(Gate::new())]);
        server.script(
            "/pause",
            vec![Fault::PauseBody {
                resource: resource(b"abcdef", "\"p\""),
                after_bytes: 2,
                gate: Gate::new(),
            }],
        );
        let clients: Vec<_> = ["/hold", "/pause"]
            .into_iter()
            .map(|route| {
                let address = server.address;
                std::thread::spawn(move || {
                    let mut stream = TcpStream::connect(address).unwrap();
                    stream
                        .set_read_timeout(Some(Duration::from_secs(10)))
                        .unwrap();
                    write!(stream, "GET {route} HTTP/1.1\r\nHost: f\r\n\r\n").unwrap();
                    let mut bytes = Vec::new();
                    let _ = stream.read_to_end(&mut bytes);
                    bytes
                })
            })
            .collect();
        assert!(server.wait_for_requests(2, Duration::from_secs(2)));
        assert!(server.wait_for_sent("/pause", 2, Duration::from_secs(2)));
        let started = Instant::now();
        drop(server);
        let replies: Vec<_> = clients.into_iter().map(|c| c.join().unwrap()).collect();
        assert!(started.elapsed() < Duration::from_secs(5));
        assert!(replies[0].is_empty());
        assert!(replies[1].ends_with(b"\r\n\r\nab"));
    }

    #[test]
    fn throttled_bodies_arrive_whole() {
        let server = FaultServer::with_throttle(Throttle {
            chunk_bytes: 3,
            per_chunk: Duration::from_millis(1),
        });
        assert_eq!(server.throttle().unwrap().chunk_bytes, 3);
        server.set_resource("/s", resource(b"0123456789", "\"s\""));
        assert_eq!(get(&server, "/s", "").body, b"0123456789");
        assert_eq!(server.requests()[0].sent_body_bytes, 10);
        assert!(server.base_url().starts_with("http://127.0.0.1:"));
        assert_eq!(server.url("/s"), format!("{}/s", server.base_url()));
    }

    #[test]
    fn byte_ranges_follow_rfc_9110() {
        assert_eq!(byte_range("bytes=0-0", 4), Some(0..1));
        assert_eq!(byte_range("bytes=2-", 4), Some(2..4));
        assert_eq!(byte_range("bytes=-9", 4), Some(0..4));
        assert_eq!(byte_range("bytes=1-99", 4), Some(1..4));
        assert_eq!(byte_range("bytes=4-", 4), None);
        assert_eq!(byte_range("bytes=0-1,3-", 4), None);
        assert_eq!(byte_range("items=0-1", 4), None);
    }
}
