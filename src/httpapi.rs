use anyhow::{Context, Result};
use serde_json::{json, Value};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

use crate::httpsrv::{read_request, respond_json};
use crate::service::KnowledgeServer;

fn tool_list(server: &KnowledgeServer) -> Value {
    json!(server.tool_specs().iter().map(|(n, d, s)| json!({ "name": n, "description": d, "inputSchema": s })).collect::<Vec<_>>())
}

fn handle(server: &Mutex<KnowledgeServer>, stream: &mut TcpStream) -> std::io::Result<()> {
    let req = read_request(stream)?;
    let mut srv = server.lock().unwrap_or_else(|e| e.into_inner());
    match (req.method.as_str(), req.path.as_str()) {
        ("GET", "/health") => {
            let cov = srv.kb_coverage();
            respond_json(stream, "200 OK", &json!({ "ok": true, "name": srv.name, "snapshot": srv.snapshot, "chunks_searchable": cov["chunks_searchable"], "retrieval": cov["vector_index"]["dense_retrieval_enabled"] }))
        }
        ("GET", "/tools") => respond_json(stream, "200 OK", &tool_list(&srv)),
        ("POST", p) if p.starts_with("/tools/") => {
            let name = &p["/tools/".len()..];
            let args: Value = if req.body.is_empty() { json!({}) } else { serde_json::from_slice(&req.body).unwrap_or(Value::Null) };
            if args.is_null() {
                return respond_json(stream, "400 Bad Request", &json!({ "error": "request body must be a JSON object of tool arguments" }));
            }
            match srv.call(name, &args) {
                Ok(v) => respond_json(stream, "200 OK", &v),
                Err(e) => respond_json(stream, "400 Bad Request", &json!({ "error": e.to_string(), "tool": name })),
            }
        }
        _ => respond_json(stream, "404 Not Found", &json!({ "error": "routes: GET /health, GET /tools, POST /tools/<name>" })),
    }
}

pub fn start(server: KnowledgeServer, bind: &str) -> Result<(SocketAddr, Arc<AtomicBool>)> {
    let listener = TcpListener::bind(bind).with_context(|| format!("bind {bind}"))?;
    let addr = listener.local_addr()?;
    listener.set_nonblocking(true)?;
    let stop = Arc::new(AtomicBool::new(false));
    let stop2 = stop.clone();
    let shared = Arc::new(Mutex::new(server));
    thread::spawn(move || {
        while !stop2.load(Ordering::SeqCst) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let _ = stream.set_nonblocking(false);
                    let _ = handle(&shared, &mut stream);
                }
                Err(_) => thread::sleep(std::time::Duration::from_millis(5)),
            }
        }
    });
    Ok((addr, stop))
}

pub fn serve_blocking(server: KnowledgeServer, bind: &str) -> Result<()> {
    let (addr, _stop) = start(server, bind)?;
    eprintln!("kb: http api on http://{addr}  (GET /health, GET /tools, POST /tools/<name>)");
    loop {
        thread::sleep(std::time::Duration::from_secs(3600));
    }
}
