//! Deterministic loopback HTTP fixtures for raster and vector tile tests.
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

pub struct TileServer {
    address: SocketAddr,
    requests: Arc<Mutex<Vec<String>>>,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}
impl TileServer {
    /// None is a 404; Some is a MIME type and response bytes. HTTP byte
    /// ranges and HEAD are handled here for COG/PMTiles fixtures too.
    pub fn start(
        handler: impl Fn(&str) -> Option<(&'static str, Vec<u8>)> + Send + Sync + 'static,
    ) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind test tile server");
        let address = listener.local_addr().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let requests = Arc::new(Mutex::new(Vec::new()));
        let (stopping, log) = (stop.clone(), requests.clone());
        let worker = std::thread::spawn(move || {
            for stream in listener.incoming() {
                if stopping.load(Ordering::Acquire) {
                    break;
                }
                let Ok(mut stream) = stream else { break };
                stream
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut request = Vec::new();
                let mut buf = [0u8; 1024];
                while request.len() < 16_384 && !request.windows(4).any(|w| w == b"\r\n\r\n") {
                    let Ok(n) = stream.read(&mut buf) else { break };
                    if n == 0 {
                        break;
                    }
                    request.extend_from_slice(&buf[..n]);
                }
                let request = String::from_utf8_lossy(&request);
                let mut words = request.split_whitespace();
                let (method, path) = (words.next().unwrap_or(""), words.next().unwrap_or(""));
                log.lock().unwrap().push(path.to_string());
                let (status, mime, mut body) = match handler(path) {
                    Some((mime, bytes)) => ("200 OK", mime, bytes),
                    None => ("404 Not Found", "text/plain", Vec::new()),
                };
                let mut status = status;
                let mut extra = String::new();
                if status == "200 OK"
                    && let Some(range) = request.lines().find_map(|line| {
                        line.to_ascii_lowercase()
                            .strip_prefix("range: bytes=")
                            .map(str::to_owned)
                    })
                {
                    if let Some((start, end)) = range.trim().split_once('-') {
                        let start = start.parse::<usize>().unwrap_or(body.len());
                        let end = end
                            .parse::<usize>()
                            .unwrap_or(body.len().saturating_sub(1))
                            .min(body.len().saturating_sub(1));
                        if start <= end && end < body.len() {
                            extra =
                                format!("Content-Range: bytes {start}-{end}/{}\r\n", body.len());
                            body = body[start..=end].to_vec();
                            status = "206 Partial Content";
                        } else {
                            status = "416 Range Not Satisfiable";
                            body.clear();
                        }
                    }
                }
                let header = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: {mime}\r\nContent-Length: {}\r\nAccept-Ranges: bytes\r\nCache-Control: max-age=604800\r\n{extra}Connection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(header.as_bytes());
                if method != "HEAD" {
                    let _ = stream.write_all(&body);
                }
            }
        });
        Self {
            address,
            requests,
            stop,
            worker: Some(worker),
        }
    }
    pub fn url(&self, path: &str) -> String {
        format!("http://{}{path}", self.address)
    }
    pub fn requests(&self) -> Vec<String> {
        self.requests.lock().unwrap().clone()
    }
}
impl Drop for TileServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        let _ = TcpStream::connect(self.address);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

/// A checkerboard tile, with RGB channels identifying its z/x/y and a
/// black opaque quadrant to catch accidental per-channel nodata masks.
pub fn png(z: u32, x: u32, y: u32, size: u32) -> Vec<u8> {
    let mut rgba = Vec::with_capacity((size * size * 4) as usize);
    for j in 0..size {
        for i in 0..size {
            let mut color = [
                ((z * 31 + 80) % 256) as u8,
                ((x * 37 + 100) % 256) as u8,
                ((y * 43 + 120) % 256) as u8,
                255,
            ];
            if (i / (size / 4).max(1) + j / (size / 4).max(1)) % 2 == 0 {
                color[0] /= 2;
                color[1] /= 2;
                color[2] /= 2;
            }
            if i < size / 8 && j < size / 8 {
                color = [0, 0, 0, 255];
            }
            rgba.extend_from_slice(&color);
        }
    }
    let mut result = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut result, size, size);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder
            .write_header()
            .unwrap()
            .write_image_data(&rgba)
            .unwrap();
    }
    result
}

pub fn coordinates(path: &str) -> Option<(u32, u32, u32)> {
    let path = path.strip_prefix('/')?.split('.').next()?;
    let mut parts = path.split('/');
    Some((
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
    ))
}
