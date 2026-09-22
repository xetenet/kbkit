use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::thread;

use crate::httpsrv::{accept_loop, host_is_local, read_request, respond_json, respond_read_error};
use crate::service::KnowledgeServer;

fn handle(server: &KnowledgeServer, bound: &SocketAddr, remote: bool, stream: &mut TcpStream) -> std::io::Result<()> {
    let req = match read_request(stream) {
        Ok(r) => r,
        Err(e) => return respond_read_error(stream, &e),
    };
    if !(remote && !bound.ip().is_loopback()) && !host_is_local(req.host.as_deref(), bound) {
        return respond_json(stream, "421 Misdirected Request", &json!({ "error": "Host must be localhost or the bound address" }));
    }
    if req.origin {
        return respond_json(stream, "403 Forbidden", &json!({ "error": "requests carrying a browser Origin are refused; this API is for local programs" }));
    }
    if req.method == "POST" && !req.content_type.as_deref().map(|c| c.starts_with("application/json")).unwrap_or(false) {
        return respond_json(stream, "415 Unsupported Media Type", &json!({ "error": "POST needs Content-Type: application/json" }));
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

fn bind(addr: &str, allow_remote: bool) -> Result<(TcpListener, SocketAddr)> {
    let wanted: Vec<SocketAddr> = std::net::ToSocketAddrs::to_socket_addrs(addr).with_context(|| format!("resolve {addr}"))?.collect();
    if wanted.is_empty() {
        bail!("{addr} resolves to no address");
    }
    if !allow_remote {
        if let Some(a) = wanted.iter().find(|a| !a.ip().is_loopback()) {
            bail!("{a} is not a loopback address; the API has no authentication, so serving it beyond this machine needs --http-allow-remote and a network you trust");
        }
    }
    let listener = TcpListener::bind(&wanted[..]).with_context(|| format!("bind {addr}"))?;
    let bound = listener.local_addr()?;
    if !bound.ip().is_loopback() {
        if !allow_remote {
            bail!("{bound} is not a loopback address; the API has no authentication, so serving it beyond this machine needs --http-allow-remote and a network you trust");
        }
        eprintln!("kb: WARNING http api reachable from the network at http://{bound} with no authentication; every chunk in the store is readable by anyone who can connect");
    } else {
        eprintln!("kb: http api on http://{bound}  (GET /health, GET /tools, POST /tools/<name>)");
    }
    Ok((listener, bound))
}

pub fn start(server: Arc<KnowledgeServer>, addr: &str, allow_remote: bool) -> Result<(SocketAddr, Arc<AtomicBool>)> {
    let (listener, bound) = bind(addr, allow_remote)?;
    let stop = Arc::new(AtomicBool::new(false));
    let stop2 = stop.clone();
    thread::spawn(move || accept_loop(listener, stop2, move |s| { let _ = handle(&server, &bound, allow_remote, s); }));
    Ok((bound, stop))
}

pub fn serve_blocking(server: Arc<KnowledgeServer>, addr: &str, allow_remote: bool) -> Result<()> {
    let (listener, bound) = bind(addr, allow_remote)?;
    accept_loop(listener, Arc::new(AtomicBool::new(false)), move |s| { let _ = handle(&server, &bound, allow_remote, s); });
    Ok(())
}
