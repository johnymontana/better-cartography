//! Controlled loopback source for revision, byte-range and cancellation tests.
//! No timing sleeps are needed to change a revision while a request is pending:
//! wait for a recorded request, then release its header/body gate explicitly.
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

#[derive(Clone, Default)]
pub struct ResponseGate(Arc<(Mutex<bool>, Condvar)>);
impl ResponseGate {
    pub fn release(&self) {
        *self.0.0.lock().unwrap() = true;
        self.0.1.notify_all();
    }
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
        !stop.load(Ordering::Acquire)
    }
}

/// Deliberately broken server behavior for client validation regressions.
#[derive(Clone, Default)]
pub enum RangeBehavior {
    #[default]
    Honor,
    Ignore,
    MalformedContentRange,
    /// Exact range body/headers, but HTTP success status200 instead of206.
    Status200WithRange,
}

#[derive(Clone)]
pub struct HttpResource {
    pub bytes: Arc<Vec<u8>>,
    /// Include quotes, as in `"revision-1"`.
    pub etag: String,
    pub mime: &'static str,
    pub before_headers: Option<ResponseGate>,
    pub range_behavior: RangeBehavior,
    /// Use 204/404 for absent bodies, or 302 with a Location extra header.
    pub status_override: Option<u16>,
    pub omit_etag: bool,
    /// Permit intentionally contradictory duplicate headers in adversarial tests.
    pub extra_headers: Vec<(String, String)>,
    /// Attach the resource body even to an error (for example an HTML/PNG 404).
    pub send_error_body: bool,
    pub before_body: Option<ResponseGate>,
}
impl HttpResource {
    pub fn new(bytes: Vec<u8>, etag: &str, mime: &'static str) -> Self {
        assert!(!etag.contains(['\r', '\n']));
        Self {
            bytes: Arc::new(bytes),
            etag: etag.into(),
            mime,
            before_headers: None,
            range_behavior: RangeBehavior::Honor,
            status_override: None,
            omit_etag: false,
            extra_headers: Vec::new(),
            send_error_body: false,
            before_body: None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct HttpRequest {
    pub method: String,
    pub path: String,
    /// Lower-case names; includes Range/If-Match for independent assertions.
    pub headers: BTreeMap<String, String>,
    pub status: u16,
    pub etag: Option<String>,
    pub sent_body_bytes: usize,
    pub completed: bool,
}

#[derive(Default)]
struct State {
    resources: BTreeMap<String, HttpResource>,
    requests: Vec<HttpRequest>,
}
pub struct TerrainHttpServer {
    address: SocketAddr,
    state: Arc<(Mutex<State>, Condvar)>,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}
impl TerrainHttpServer {
    pub fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let address = listener.local_addr().unwrap();
        let state = Arc::new((Mutex::new(State::default()), Condvar::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let (shared, stopping) = (state.clone(), stop.clone());
        let worker = std::thread::spawn(move || {
            let mut handlers: Vec<JoinHandle<()>> = Vec::new();
            while !stopping.load(Ordering::Acquire) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        // Fixture clients are local/trusted, but concurrency is still bounded.
                        if handlers.len() >= 64 {
                            let mut live = Vec::new();
                            for handle in handlers.drain(..) {
                                if handle.is_finished() {
                                    handle.join().unwrap();
                                } else {
                                    live.push(handle);
                                }
                            }
                            handlers = live;
                        }
                        if handlers.len() >= 64 {
                            drop(stream);
                            continue;
                        }
                        let (state, stop) = (shared.clone(), stopping.clone());
                        handlers.push(std::thread::spawn(move || serve(stream, state, stop)));
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(2))
                    }
                    Err(e) => panic!("fixture accept failed: {e}"),
                }
            }
            for handle in handlers {
                handle.join().unwrap();
            }
        });
        Self {
            address,
            state,
            stop,
            worker: Some(worker),
        }
    }
    pub fn url(&self, path: &str) -> String {
        format!("http://{}{path}", self.address)
    }
    pub fn set(&self, path: &str, resource: HttpResource) {
        assert!(path.starts_with('/'));
        assert!(
            resource
                .status_override
                .is_none_or(|s| matches!(s, 200 | 204 | 206 | 302 | 401 | 403 | 404 | 500))
        );
        assert!(
            resource
                .extra_headers
                .iter()
                .all(|(key, value)| !key.contains(['\r', '\n', ':'])
                    && !value.contains(['\r', '\n']))
        );
        self.state
            .0
            .lock()
            .unwrap()
            .resources
            .insert(path.into(), resource);
    }
    pub fn remove(&self, path: &str) {
        self.state.0.lock().unwrap().resources.remove(path);
    }
    pub fn requests(&self) -> Vec<HttpRequest> {
        self.state.0.lock().unwrap().requests.clone()
    }
    /// Wait until a client reaches the server, even if its response is gated.
    pub fn wait_for_requests(&self, count: usize, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let mut state = self.state.0.lock().unwrap();
        while state.requests.len() < count {
            let Some(left) = deadline.checked_duration_since(Instant::now()) else {
                return false;
            };
            state = self.state.1.wait_timeout(state, left).unwrap().0;
        }
        true
    }
}
impl Drop for TerrainHttpServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            worker.join().unwrap();
        }
    }
}

fn serve(mut stream: TcpStream, shared: Arc<(Mutex<State>, Condvar)>, stop: Arc<AtomicBool>) {
    // Accepted sockets can inherit the listener's nonblocking mode on macOS.
    // Timeouts do not clear it: a gap between header fragments would otherwise
    // return WouldBlock and close a valid request before it reaches the log.
    stream.set_nonblocking(false).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    stream
        .set_write_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let mut bytes = Vec::new();
    let mut buffer = [0; 1024];
    while bytes.len() < 16_384 && !bytes.windows(4).any(|w| w == b"\r\n\r\n") {
        let Ok(n) = stream.read(&mut buffer) else {
            return;
        };
        if n == 0 {
            return;
        }
        bytes.extend_from_slice(&buffer[..n]);
    }
    if !bytes.windows(4).any(|w| w == b"\r\n\r\n") {
        return;
    }
    let text = String::from_utf8_lossy(&bytes);
    let mut lines = text.lines();
    let mut first = lines.next().unwrap_or_default().split_whitespace();
    let method = first.next().unwrap_or_default().to_string();
    let path = first.next().unwrap_or_default().to_string();
    let headers: BTreeMap<String, String> = lines
        .filter_map(|line| line.split_once(':'))
        .map(|(key, value)| (key.to_ascii_lowercase(), value.trim().into()))
        .collect();
    let resource = shared.0.lock().unwrap().resources.get(&path).cloned();
    let mut status = 200;
    let mut range = resource.as_ref().map_or(0..0, |r| 0..r.bytes.len());
    if !matches!(method.as_str(), "GET" | "HEAD") {
        status = 405;
    } else if let Some(r) = &resource {
        if headers
            .get("if-match")
            .is_some_and(|v| v != "*" && v != &r.etag)
        {
            status = 412;
        } else if headers
            .get("if-none-match")
            .is_some_and(|v| v == "*" || v == &r.etag)
        {
            status = 304;
        } else if let Some(value) = headers.get("range")
            && headers.get("if-range").is_none_or(|v| v == &r.etag)
            && !matches!(r.range_behavior, RangeBehavior::Ignore)
        {
            match byte_range(value, r.bytes.len()) {
                Some(requested) => {
                    range = requested;
                    status = 206;
                }
                None => status = 416,
            }
        }
    } else {
        status = 404;
    }
    if let Some(overridden) = resource.as_ref().and_then(|r| r.status_override) {
        status = overridden;
    }
    if !matches!(status, 200 | 206) {
        range = resource
            .as_ref()
            .filter(|r| r.send_error_body)
            .map_or(0..0, |r| 0..r.bytes.len());
    }
    let wire_status = if status == 206
        && resource
            .as_ref()
            .is_some_and(|r| matches!(r.range_behavior, RangeBehavior::Status200WithRange))
    {
        200
    } else {
        status
    };
    let index = {
        let mut state = shared.0.lock().unwrap();
        let index = state.requests.len();
        state.requests.push(HttpRequest {
            method: method.clone(),
            path,
            headers,
            status: wire_status,
            etag: resource
                .as_ref()
                .filter(|r| !r.omit_etag)
                .map(|r| r.etag.clone()),
            sent_body_bytes: 0,
            completed: false,
        });
        shared.1.notify_all();
        index
    };
    if resource
        .as_ref()
        .and_then(|r| r.before_headers.as_ref())
        .is_some_and(|g| !g.wait(&stop))
    {
        return;
    }
    let reason = match wire_status {
        200 => "OK",
        204 => "No Content",
        206 => "Partial Content",
        302 => "Found",
        304 => "Not Modified",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        500 => "Internal Server Error",
        405 => "Method Not Allowed",
        412 => "Precondition Failed",
        416 => "Range Not Satisfiable",
        _ => unreachable!(),
    };
    let mut response = format!(
        "HTTP/1.1 {wire_status} {reason}\r\nContent-Length: {}\r\nAccept-Ranges: bytes\r\nCache-Control: no-store\r\nConnection: close\r\n",
        range.len()
    );
    if let Some(r) = &resource {
        response.push_str(&format!(
            "Content-Type: {}\r\nLast-Modified: Wed, 01 Jan 2020 00:00:00 GMT\r\n",
            r.mime
        ));
        if !r.omit_etag {
            response.push_str(&format!("ETag: {}\r\n", r.etag));
        }
        if status == 206 && matches!(r.range_behavior, RangeBehavior::MalformedContentRange) {
            response.push_str("Content-Range: bytes malformed\r\n");
        } else if status == 206 {
            response.push_str(&format!(
                "Content-Range: bytes {}-{}/{}\r\n",
                range.start,
                range.end - 1,
                r.bytes.len()
            ));
        }
        if status == 416 {
            response.push_str(&format!("Content-Range: bytes */{}\r\n", r.bytes.len()));
        }
    }
    if let Some(r) = &resource {
        for (key, value) in &r.extra_headers {
            response.push_str(&format!("{key}: {value}\r\n"));
        }
    }
    response.push_str("\r\n");
    if stream.write_all(response.as_bytes()).is_err() {
        return;
    }
    let mut sent = 0;
    if method != "HEAD"
        && resource
            .as_ref()
            .is_some_and(|r| matches!(status, 200 | 206) || r.send_error_body)
    {
        let r = resource.as_ref().unwrap();
        if r.before_body.as_ref().is_some_and(|g| !g.wait(&stop)) {
            return;
        }
        for chunk in r.bytes[range].chunks(16 * 1024) {
            if stop.load(Ordering::Acquire) || stream.write_all(chunk).is_err() {
                break;
            }
            sent += chunk.len();
        }
    }
    let mut state = shared.0.lock().unwrap();
    state.requests[index].sent_body_bytes = sent;
    state.requests[index].completed = true;
    shared.1.notify_all();
}

fn byte_range(value: &str, length: usize) -> Option<std::ops::Range<usize>> {
    let (start, end) = value.strip_prefix("bytes=")?.split_once('-')?;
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

#[cfg(test)]
mod tests {
    use super::*;
    fn request(url: &str, headers: &str) -> String {
        let (host, path) = url
            .strip_prefix("http://")
            .unwrap()
            .split_once('/')
            .unwrap();
        let mut stream = TcpStream::connect(host).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        write!(
            stream,
            "GET /{path} HTTP/1.1\r\nHost: {host}\r\n{headers}\r\n"
        )
        .unwrap();
        let mut text = String::new();
        stream.read_to_string(&mut text).unwrap();
        text
    }
    #[test]
    fn fragmented_headers_wait_for_completion_and_record_one_request() {
        let server = TerrainHttpServer::start();
        server.set(
            "/dem",
            HttpResource::new(b"abcdefgh".to_vec(), "\"one\"", "application/octet-stream"),
        );
        let mut stream =
            TcpStream::connect_timeout(&server.address, Duration::from_secs(2)).unwrap();
        stream
            .set_write_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        stream
            .set_read_timeout(Some(Duration::from_millis(100)))
            .unwrap();
        // A read deadline creates a real gap on the wire, rather than assuming
        // separate writes will arrive in separate reads. Neither an incomplete
        // header value nor a split final CRLF may close or complete the request.
        for fragment in [
            &b"GET /dem HTTP/1.1\r\nHost: fixture\r\nRange: bytes=2-"[..],
            &b"4\r\nIf-Match: \"one\"\r\n\r"[..],
        ] {
            stream.write_all(fragment).unwrap();
            let waiting = stream.read(&mut [0; 1]);
            assert!(
                matches!(&waiting, Err(error) if matches!(
                    error.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                )),
                "Incomplete headers must keep the connection open: {waiting:?}"
            );
            assert!(server.requests().is_empty());
        }
        stream.write_all(b"\n").unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).unwrap();
        assert!(response.starts_with("HTTP/1.1 206 Partial Content\r\n"));
        assert!(response.contains("Content-Range: bytes 2-4/8\r\n"));
        assert!(response.ends_with("\r\n\r\ncde"));
        let requests = server.requests();
        assert_eq!(requests.len(), 1);
        let request = &requests[0];
        assert_eq!(request.method, "GET");
        assert_eq!(request.path, "/dem");
        assert_eq!(request.headers["range"], "bytes=2-4");
        assert_eq!(request.headers["if-match"], "\"one\"");
        assert_eq!(request.status, 206);
        assert_eq!(request.etag.as_deref(), Some("\"one\""));
        assert_eq!(request.sent_body_bytes, 3);
        assert!(request.completed);
    }
    #[test]
    fn revised_etags_ranges_and_preconditions_are_real_http() {
        let server = TerrainHttpServer::start();
        server.set(
            "/dem",
            HttpResource::new(b"abcdefgh".to_vec(), "\"one\"", "application/octet-stream"),
        );
        let first = request(
            &server.url("/dem"),
            "Range: bytes=2-4\r\nIf-Match: \"one\"\r\n",
        );
        assert!(first.starts_with("HTTP/1.1 206"));
        assert!(first.ends_with("cde"));
        assert!(first.contains("Content-Range: bytes 2-4/8"));
        server.set(
            "/dem",
            HttpResource::new(b"ABCDEFGH".to_vec(), "\"two\"", "application/octet-stream"),
        );
        assert!(request(&server.url("/dem"), "If-Match: \"one\"\r\n").starts_with("HTTP/1.1 412"));
        assert!(request(&server.url("/dem"), "Range: bytes=-2\r\n").ends_with("GH"));
        assert!(request(&server.url("/dem"), "Range: bytes=20-\r\n").starts_with("HTTP/1.1 416"));
    }
    #[test]
    fn gates_release_without_blocking_other_requests_and_drop_unblocks_workers() {
        let server = TerrainHttpServer::start();
        let gate = ResponseGate::default();
        let mut slow = HttpResource::new(b"slow".to_vec(), "\"s\"", "text/plain");
        slow.before_body = Some(gate.clone());
        server.set("/slow", slow);
        server.set(
            "/fast",
            HttpResource::new(b"fast".to_vec(), "\"f\"", "text/plain"),
        );
        let url = server.url("/slow");
        let worker = std::thread::spawn(move || request(&url, ""));
        assert!(server.wait_for_requests(1, Duration::from_secs(2)));
        assert!(request(&server.url("/fast"), "").ends_with("fast"));
        gate.release();
        assert!(worker.join().unwrap().ends_with("slow"));
        let mut blocked = HttpResource::new(vec![], "\"blocked\"", "text/plain");
        blocked.before_headers = Some(ResponseGate::default());
        server.set("/blocked", blocked);
        let url = server.url("/blocked");
        let worker = std::thread::spawn(move || request(&url, ""));
        assert!(server.wait_for_requests(3, Duration::from_secs(2)));
        drop(server);
        assert!(worker.join().unwrap().is_empty());
    }
}
