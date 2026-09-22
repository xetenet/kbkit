use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

pub const MAX_HEADER_BYTES: usize = 8 * 1024;
pub const MAX_BODY_BYTES: usize = 1024 * 1024;
pub const READ_TIMEOUT: Duration = Duration::from_secs(5);

pub struct Request {
    pub method: String,
    pub path: String,
    pub host: Option<String>,
    pub body: Vec<u8>,
}

pub enum ReadError {
    Io(std::io::Error),
    HeadersTooLarge,
    BodyTooLarge,
    Malformed,
}

impl From<std::io::Error> for ReadError {
    fn from(e: std::io::Error) -> Self {
        ReadError::Io(e)
    }
}

pub fn read_request(stream: &mut TcpStream) -> Result<Request, ReadError> {
    stream.set_read_timeout(Some(READ_TIMEOUT))?;
    let mut buf: Vec<u8> = Vec::with_capacity(4096);
    let mut tmp = [0u8; 8192];
    let mut header_end = None;
    let mut content_length = 0usize;
    let mut host = None;
    while header_end.is_none() {
        let n = stream.read(&mut tmp)?;
        if n == 0 {
            return Err(ReadError::Malformed);
        }
        let scan_from = buf.len().saturating_sub(3);
        buf.extend_from_slice(&tmp[..n]);
        if let Some(pos) = buf[scan_from..].windows(4).position(|w| w == b"\r\n\r\n") {
            let end = scan_from + pos + 4;
            header_end = Some(end);
            let head = String::from_utf8_lossy(&buf[..end - 4]).to_string();
            for line in head.lines().skip(1) {
                let lower = line.to_ascii_lowercase();
                if let Some(v) = lower.strip_prefix("content-length:") {
                    content_length = v.trim().parse().map_err(|_| ReadError::Malformed)?;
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
    Ok(Request { method, path, host, body: buf[h..h + content_length].to_vec() })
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
        ReadError::Io(_) => Ok(()),
    }
}

pub fn host_is_local(host: Option<&str>, bound: &std::net::SocketAddr) -> bool {
    let h = match host {
        Some(h) => h.trim().to_ascii_lowercase(),
        None => return false,
    };
    let name = h.rsplit_once(':').map(|(n, _)| n).unwrap_or(&h).trim_matches(|c| c == '[' || c == ']');
    matches!(name, "localhost" | "127.0.0.1" | "::1") || name == bound.ip().to_string()
}

pub fn accept_loop<F>(listener: TcpListener, stop: Arc<AtomicBool>, handler: F)
where
    F: Fn(&mut TcpStream) + Send + Sync + 'static,
{
    let handler = Arc::new(handler);
    let _ = listener.set_nonblocking(true);
    while !stop.load(Ordering::SeqCst) {
        match listener.accept() {
            Ok((mut stream, _)) => {
                let _ = stream.set_nonblocking(false);
                let h = handler.clone();
                thread::spawn(move || {
                    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| h(&mut stream)));
                });
            }
            Err(_) => thread::sleep(Duration::from_millis(10)),
        }
    }
}
