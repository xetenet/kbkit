use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

pub const MAX_HEADER_BYTES: usize = 8 * 1024;
pub const MAX_BODY_BYTES: usize = 1024 * 1024;
pub const READ_TIMEOUT: Duration = Duration::from_secs(5);

pub struct Request {
    pub method: String,
    pub path: String,
    pub host: Option<String>,
    pub content_type: Option<String>,
    pub origin: bool,
    pub origin_value: Option<String>,
    pub body: Vec<u8>,
}

pub enum ReadError {
    Io(std::io::Error),
    HeadersTooLarge,
    BodyTooLarge,
    Malformed,
    Timeout,
}

pub const REQUEST_DEADLINE: Duration = Duration::from_secs(15);
pub const WRITE_TIMEOUT: Duration = Duration::from_secs(10);
pub const MAX_CONNECTIONS: usize = 64;

impl From<std::io::Error> for ReadError {
    fn from(e: std::io::Error) -> Self {
        ReadError::Io(e)
    }
}

pub fn read_request(stream: &mut TcpStream) -> Result<Request, ReadError> {
    stream.set_read_timeout(Some(READ_TIMEOUT))?;
    stream.set_write_timeout(Some(WRITE_TIMEOUT))?;
    let started = Instant::now();
    let mut buf: Vec<u8> = Vec::with_capacity(4096);
    let mut tmp = [0u8; 8192];
    let mut header_end = None;
    let mut content_length = 0usize;
    let mut host = None;
    let mut content_type = None;
    let mut origin = false;
    let mut origin_value = None;
    while header_end.is_none() {
        if started.elapsed() > REQUEST_DEADLINE {
            return Err(ReadError::Timeout);
        }
        let n = stream.read(&mut tmp)?;
        if n == 0 {
            return Err(ReadError::Malformed);
        }
        let scan_from = buf.len().saturating_sub(3);
        buf.extend_from_slice(&tmp[..n]);
        if let Some(pos) = buf[scan_from..].windows(4).position(|w| w == b"\r\n\r\n") {
            let end = scan_from + pos + 4;
            if end - 4 > MAX_HEADER_BYTES {
                return Err(ReadError::HeadersTooLarge);
            }
            header_end = Some(end);
            let head = String::from_utf8_lossy(&buf[..end - 4]).to_string();
            for line in head.lines().skip(1) {
                let lower = line.to_ascii_lowercase();
                if let Some(v) = lower.strip_prefix("content-length:") {
                    content_length = v.trim().parse().map_err(|_| ReadError::Malformed)?;
                }
                if let Some(v) = lower.strip_prefix("content-type:") {
                    content_type = Some(v.trim().to_string());
                }
                if lower.starts_with("origin:") {
                    origin = true;
                    origin_value = Some(line[7..].trim().to_string());
                }
                if let Some(v) = line.get(..5).filter(|p| p.eq_ignore_ascii_case("host:")).map(|_| line[5..].trim()) {
                    host = Some(v.to_string());
                }
            }
        } else if buf.len() > MAX_HEADER_BYTES {
            return Err(ReadError::HeadersTooLarge);
        }
    }
    let h = header_end.unwrap_or(0);
    if content_length > MAX_BODY_BYTES {
        return Err(ReadError::BodyTooLarge);
    }
    while buf.len() < h + content_length {
        if started.elapsed() > REQUEST_DEADLINE {
            return Err(ReadError::Timeout);
        }
        let n = stream.read(&mut tmp)?;
        if n == 0 {
            return Err(ReadError::Malformed);
        }
        buf.extend_from_slice(&tmp[..n]);
    }
    let head = String::from_utf8_lossy(&buf[..h]).to_string();
    let mut parts = head.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let path = parts.next().unwrap_or("/").to_string();
    Ok(Request { method, path, host, content_type, origin, origin_value, body: buf[h..h + content_length].to_vec() })
}

pub fn respond(stream: &mut TcpStream, status: &str, content_type: &str, body: &[u8]) -> std::io::Result<()> {
    let head = format!("HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
    stream.write_all(head.as_bytes())?;
    stream.write_all(body)?;
    stream.flush()
}

pub fn respond_json(stream: &mut TcpStream, status: &str, value: &serde_json::Value) -> std::io::Result<()> {
    respond(stream, status, "application/json", value.to_string().as_bytes())
}

pub fn respond_read_error(stream: &mut TcpStream, e: &ReadError) -> std::io::Result<()> {
    match e {
        ReadError::HeadersTooLarge => respond_json(stream, "431 Request Header Fields Too Large", &serde_json::json!({ "error": "headers exceed 8 KiB" })),
        ReadError::BodyTooLarge => respond_json(stream, "413 Content Too Large", &serde_json::json!({ "error": "body exceeds 1 MiB" })),
        ReadError::Malformed => respond_json(stream, "400 Bad Request", &serde_json::json!({ "error": "malformed request" })),
        ReadError::Timeout => respond_json(stream, "408 Request Timeout", &serde_json::json!({ "error": "request not complete within 15 s" })),
        ReadError::Io(_) => Ok(()),
    }
}

pub fn host_is_local(host: Option<&str>, bound: &std::net::SocketAddr) -> bool {
    let h = match host {
        Some(h) => h.trim().to_ascii_lowercase(),
        None => return false,
    };
    let name: &str = if let Some(rest) = h.strip_prefix('[') {
        rest.split(']').next().unwrap_or("")
    } else if h.matches(':').count() == 1 {
        h.split(':').next().unwrap_or("")
    } else {
        &h
    };
    matches!(name, "localhost" | "127.0.0.1" | "::1") || name == bound.ip().to_string()
}

pub fn accept_loop<F>(listener: TcpListener, stop: Arc<AtomicBool>, handler: F)
where
    F: Fn(&mut TcpStream) + Send + Sync + 'static,
{
    let handler = Arc::new(handler);
    let active = Arc::new(AtomicUsize::new(0));
    let _ = listener.set_nonblocking(true);
    while !stop.load(Ordering::SeqCst) {
        match listener.accept() {
            Ok((mut stream, _)) => {
                let _ = stream.set_nonblocking(false);
                let _ = stream.set_write_timeout(Some(WRITE_TIMEOUT));
                if active.load(Ordering::SeqCst) >= MAX_CONNECTIONS {
                    let _ = respond_json(&mut stream, "503 Service Unavailable", &serde_json::json!({ "error": "too many connections" }));
                    continue;
                }
                active.fetch_add(1, Ordering::SeqCst);
                let h = handler.clone();
                let a = active.clone();
                let spawned = thread::Builder::new().name("kb-http".into()).spawn(move || {
                    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| h(&mut stream)));
                    a.fetch_sub(1, Ordering::SeqCst);
                });
                if spawned.is_err() {
                    active.fetch_sub(1, Ordering::SeqCst);
                }
            }
            Err(_) => thread::sleep(Duration::from_millis(10)),
        }
    }
}
