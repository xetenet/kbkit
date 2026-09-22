use anyhow::{Context, Result};
use serde_json::{json, Value};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::thread;

use crate::httpsrv::{accept_loop, host_is_local, read_request, respond_json, respond_read_error};
use crate::service::KnowledgeServer;

fn handle(server: &KnowledgeServer, bound: &SocketAddr, stream: &mut TcpStream) -> std::io::Result<()> {
    let req = match read_request(stream) {
        Ok(r) => r,
        Err(e) => return respond_read_error(stream, &e),
    };
    if !host_is_local(req.host.as_deref(), bound) {
        return respond_json(stream, "421 Misdirected Request", &json!({ "error": "Host must be localhost or the bound address" }));
    }
    match (req.method.as_str(), req.path.as_str()) {
        ("GET", "/health") => {
            let cov = server.kb_coverage();
            respond_json(stream, "200 OK", &json!({ "ok": true, "name": server.name, "snapshot": server.snapshot, "chunks_searchable": cov["chunks_searchable"], "dense": cov["vector_index"]["dense_retrieval_enabled"] }))
        }
        ("GET", "/tools") => respond_json(stream, "200 OK", &json!(server.tool_json())),
        ("POST", p) if p.starts_with("/tools/") => {
            let name = &p["/tools/".len()..];
            if !server.tool_names().iter().any(|n| n == name) {
                return respond_json(stream, "404 Not Found", &json!({ "error": format!("no tool {name:?}"), "tools": server.tool_names() }));
            }
            let args: Value = if req.body.is_empty() { json!({}) } else { serde_json::from_slice(&req.body).unwrap_or(Value::Null) };
            if !args.is_object() {
                return respond_json(stream, "400 Bad Request", &json!({ "error": "request body must be a JSON object of tool arguments" }));
            }
            match server.call(name, &args) {
                Ok(v) => respond_json(stream, "200 OK", &v),
                Err(e) => respond_json(stream, "400 Bad Request", &json!({ "error": e.to_string(), "tool": name })),
            }
        }
        _ => respond_json(stream, "404 Not Found", &json!({ "error": "routes: GET /health, GET /tools, POST /tools/<name>" })),
    }
}

fn bind(addr: &str) -> Result<(TcpListener, SocketAddr)> {
    let listener = TcpListener::bind(addr).with_context(|| format!("bind {addr}"))?;
    let bound = listener.local_addr()?;
    Ok((listener, bound))
}

pub fn start(server: Arc<KnowledgeServer>, addr: &str) -> Result<(SocketAddr, Arc<AtomicBool>)> {
    let (listener, bound) = bind(addr)?;
    let stop = Arc::new(AtomicBool::new(false));
    let stop2 = stop.clone();
    thread::spawn(move || accept_loop(listener, stop2, move |s| { let _ = handle(&server, &bound, s); }));
    Ok((bound, stop))
}

pub fn serve_blocking(server: Arc<KnowledgeServer>, addr: &str) -> Result<()> {
    let (listener, bound) = bind(addr)?;
    eprintln!("kb: http api on http://{bound}  (GET /health, GET /tools, POST /tools/<name>)");
    accept_loop(listener, Arc::new(AtomicBool::new(false)), move |s| { let _ = handle(&server, &bound, s); });
    Ok(())
}
