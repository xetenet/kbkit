use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread;

use crate::httpsrv::{accept_loop, read_request, respond_json, respond_read_error};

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
    let req = match read_request(stream) {
        Ok(r) => r,
        Err(e) => return respond_read_error(stream, &e),
    };
    if fail_first.load(Ordering::SeqCst) > 0 {
        fail_first.fetch_sub(1, Ordering::SeqCst);
        return respond_json(stream, "503 Service Unavailable", &serde_json::json!({ "error": "warming up" }));
    }
    if req.path == "/health" {
        return respond_json(stream, "200 OK", &serde_json::json!({ "status": "ok" }));
    }
    let json: serde_json::Value = serde_json::from_slice(&req.body).unwrap_or(serde_json::Value::Null);
    if req.path.starts_with("/v1/chat/completions") {
        let text = json["messages"].as_array().map(|m| m.iter().filter_map(|x| x["content"].as_str()).collect::<Vec<_>>().join("
")).unwrap_or_default();
        let privileged = text.contains("PRIVILEGE-MARKER");
        let content = if text.contains("GARBLE-MARKER") { "I cannot say.".to_string() } else { serde_json::json!({ "privileged": privileged, "reason": "fake" }).to_string() };
        return respond_json(stream, "200 OK", &serde_json::json!({ "choices": [{ "message": { "role": "assistant", "content": content } }] }));
    }
    if req.path.starts_with("/v1/rerank") {
        let query = json["query"].as_str().unwrap_or("").to_lowercase();
        let docs: Vec<String> = json["documents"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect()).unwrap_or_default();
        if docs.iter().any(|d| d.contains(poison)) {
            return respond_json(stream, "500 Internal Server Error", &serde_json::json!({ "error": "batch too large" }));
        }
        let mut scored: Vec<(usize, f64)> = docs.iter().enumerate().map(|(i, d)| (i, query.split_whitespace().filter(|w| d.to_lowercase().contains(*w)).count() as f64 - i as f64 * 0.01)).collect();
        scored.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
        let results: Vec<serde_json::Value> = scored.iter().map(|(i, s)| serde_json::json!({ "index": i, "relevance_score": s })).collect();
        return respond_json(stream, "200 OK", &serde_json::json!({ "results": results }));
    }
    let inputs: Vec<String> = json["input"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect()).unwrap_or_default();
    if inputs.iter().any(|t| t.contains(poison)) {
        return respond_json(stream, "400 Bad Request", &serde_json::json!({ "error": "input too long" }));
    }
    let data: Vec<serde_json::Value> = inputs.iter().enumerate().rev().map(|(i, t)| serde_json::json!({ "index": i, "embedding": vector_for(t, dim) })).collect();
    respond_json(stream, "200 OK", &serde_json::json!({ "data": data }))
}

impl FakeEmbed {
    pub fn start(dim: usize, poison: &str, fail_first: usize) -> std::io::Result<FakeEmbed> {
        Self::start_on("127.0.0.1:0", dim, poison, fail_first)
    }

    pub fn start_on(bind: &str, dim: usize, poison: &str, fail_first: usize) -> std::io::Result<FakeEmbed> {
        let listener = TcpListener::bind(bind)?;
        let addr = listener.local_addr()?;
        let requests = Arc::new(AtomicUsize::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let poison = poison.to_string();
        let fails = Arc::new(AtomicUsize::new(fail_first));
        let (req2, stop2) = (requests.clone(), stop.clone());
        thread::spawn(move || {
            accept_loop(listener, stop2, move |s| {
                req2.fetch_add(1, Ordering::SeqCst);
                let _ = handle(s, dim, &poison, &fails);
            })
        });
        Ok(FakeEmbed { url: format!("http://{addr}"), dim, requests, stop })
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

impl Drop for FakeEmbed {
    fn drop(&mut self) {
        self.stop();
    }
}
