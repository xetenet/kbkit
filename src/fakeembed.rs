use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread;

use crate::httpsrv::{read_request, respond_json};

pub struct FakeEmbed {
    pub url: String,
    pub dim: usize,
    pub requests: Arc<AtomicUsize>,
    stop: Arc<AtomicBool>,
}

fn vector_for(text: &str, dim: usize) -> Vec<f32> {
    let mut v = vec![0.0f32; dim];
    for (i, b) in text.bytes().enumerate() {
        v[(i + b as usize) % dim] += (b as f32 % 13.0) + 1.0;
    }
    v
}

fn handle(stream: &mut TcpStream, dim: usize, poison: &str, fail_first: &AtomicUsize) -> std::io::Result<()> {
    let req = read_request(stream)?;
    if req.method == "GET" && req.path.starts_with("/v1/models") {
        return respond_json(stream, "200 OK", &serde_json::json!({ "data": [{ "id": "fake-embed" }] }));
    }
    if fail_first.load(Ordering::SeqCst) > 0 {
        fail_first.fetch_sub(1, Ordering::SeqCst);
        return respond_json(stream, "503 Service Unavailable", &serde_json::json!({ "error": "warming up" }));
    }
    let json: serde_json::Value = serde_json::from_slice(&req.body).unwrap_or(serde_json::Value::Null);
    let inputs: Vec<String> = json["input"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect()).unwrap_or_default();
    if inputs.iter().any(|t| t.contains(poison)) {
        return respond_json(stream, "400 Bad Request", &serde_json::json!({ "error": "input too long" }));
    }
    let data: Vec<serde_json::Value> = inputs.iter().enumerate().rev().map(|(i, t)| serde_json::json!({ "index": i, "embedding": vector_for(t, dim) })).collect();
    respond_json(stream, "200 OK", &serde_json::json!({ "data": data }))
}

impl FakeEmbed {
    pub fn start(dim: usize, poison: &str, fail_first: usize) -> std::io::Result<FakeEmbed> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let addr = listener.local_addr()?;
        listener.set_nonblocking(true)?;
        let requests = Arc::new(AtomicUsize::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let poison = poison.to_string();
        let fails = Arc::new(AtomicUsize::new(fail_first));
        let (req2, stop2) = (requests.clone(), stop.clone());
        thread::spawn(move || {
            while !stop2.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        req2.fetch_add(1, Ordering::SeqCst);
                        let _ = stream.set_nonblocking(false);
                        let _ = handle(&mut stream, dim, &poison, &fails);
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
