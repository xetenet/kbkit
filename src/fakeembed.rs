use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread;

pub struct FakeEmbed {
    pub url: String,
    pub dim: usize,
    pub requests: Arc<AtomicUsize>,
    stop: Arc<std::sync::atomic::AtomicBool>,
}

fn vector_for(text: &str, dim: usize) -> Vec<f32> {
    let mut v = vec![0.0f32; dim];
    for (i, b) in text.bytes().enumerate() {
        v[(i + b as usize) % dim] += (b as f32 % 13.0) + 1.0;
    }
    v
}

fn handle(mut stream: TcpStream, dim: usize, poison: &str, fail_first: &AtomicUsize) {
    let mut buf = Vec::new();
    let mut tmp = [0u8; 4096];
    let mut header_end = None;
    let mut content_length = 0usize;
    loop {
        let n = match stream.read(&mut tmp) {
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };
        buf.extend_from_slice(&tmp[..n]);
        if header_end.is_none() {
            if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                header_end = Some(pos + 4);
                let head = String::from_utf8_lossy(&buf[..pos]).to_lowercase();
                for line in head.lines() {
                    if let Some(v) = line.strip_prefix("content-length:") {
                        content_length = v.trim().parse().unwrap_or(0);
                    }
                }
            }
        }
        if let Some(h) = header_end {
            if buf.len() >= h + content_length {
                break;
            }
        }
    }
    let body = header_end.map(|h| &buf[h..]).unwrap_or(&[]);
    let head = String::from_utf8_lossy(&buf[..header_end.unwrap_or(0)]).to_string();
    let (status, payload) = if head.starts_with("GET /v1/models") {
        ("200 OK", r#"{"data":[{"id":"fake-embed"}]}"#.to_string())
    } else if fail_first.load(Ordering::SeqCst) > 0 {
        fail_first.fetch_sub(1, Ordering::SeqCst);
        ("503 Service Unavailable", r#"{"error":"warming up"}"#.to_string())
    } else {
        let json: serde_json::Value = serde_json::from_slice(body).unwrap_or(serde_json::Value::Null);
        let inputs: Vec<String> = json["input"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect()).unwrap_or_default();
        if inputs.iter().any(|t| t.contains(poison)) {
            ("400 Bad Request", r#"{"error":"input too long"}"#.to_string())
        } else {
            let data: Vec<serde_json::Value> = inputs
                .iter()
                .enumerate()
                .rev()
                .map(|(i, t)| serde_json::json!({ "index": i, "embedding": vector_for(t, dim) }))
                .collect();
            ("200 OK", serde_json::json!({ "data": data }).to_string())
        }
    };
    let resp = format!("HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}", payload.len());
    let _ = stream.write_all(resp.as_bytes());
    let _ = stream.flush();
}

impl FakeEmbed {
    pub fn start(dim: usize, poison: &str, fail_first: usize) -> std::io::Result<FakeEmbed> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let addr = listener.local_addr()?;
        listener.set_nonblocking(true)?;
        let requests = Arc::new(AtomicUsize::new(0));
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let poison = poison.to_string();
        let fails = Arc::new(AtomicUsize::new(fail_first));
        let (req2, stop2, fails2) = (requests.clone(), stop.clone(), fails.clone());
        thread::spawn(move || {
            while !stop2.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        req2.fetch_add(1, Ordering::SeqCst);
                        let _ = stream.set_nonblocking(false);
                        handle(stream, dim, &poison, &fails2);
                    }
                    Err(_) => thread::sleep(std::time::Duration::from_millis(5)),
                }
            }
        });
        Ok(FakeEmbed { url: format!("http://{addr}"), dim, requests, stop })
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}
