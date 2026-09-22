use anyhow::Result;
use serde_json::{json, Value};
use std::io::{BufRead, Write};

use crate::service::KnowledgeServer;

pub const PROTOCOL_VERSION: &str = "2025-06-18";

fn error(id: &Value, code: i64, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

fn result(id: &Value, value: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": value })
}

pub fn handle(server: &mut KnowledgeServer, msg: &Value) -> Option<Value> {
    let id = msg.get("id").cloned().unwrap_or(Value::Null);
    let method = msg.get("method").and_then(|m| m.as_str()).unwrap_or("");
    let params = msg.get("params").cloned().unwrap_or(json!({}));
    if method.starts_with("notifications/") {
        return None;
    }
    if id.is_null() && method.is_empty() {
        return Some(error(&Value::Null, -32600, "invalid request: no method"));
    }
    let out = match method {
        "initialize" => {
            let requested = params.get("protocolVersion").and_then(|v| v.as_str()).unwrap_or(PROTOCOL_VERSION);
            json!({
                "protocolVersion": requested,
                "capabilities": { "tools": { "listChanged": false } },
                "serverInfo": { "name": server.name, "version": env!("CARGO_PKG_VERSION") },
                "instructions": "Read-only access to a kbkit knowledge base. Every tool returns source text verbatim with provenance and never summarises; read each response's notes before answering.",
            })
        }
        "ping" => json!({}),
        "tools/list" => json!({
            "tools": server.tool_specs().iter().map(|(n, d, s)| json!({
                "name": n,
                "description": d,
                "inputSchema": s,
                "annotations": { "readOnlyHint": true, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false },
            })).collect::<Vec<_>>()
        }),
        "tools/call" => {
            let name = params.get("name").and_then(|n| n.as_str()).unwrap_or("");
            let args = params.get("arguments").cloned().unwrap_or(json!({}));
            match server.call(name, &args) {
                Ok(v) => json!({ "content": [{ "type": "text", "text": v.to_string() }], "structuredContent": v, "isError": false }),
                Err(e) => json!({ "content": [{ "type": "text", "text": e.to_string() }], "isError": true }),
            }
        }
        other => return Some(error(&id, -32601, &format!("method not found: {other}"))),
    };
    Some(result(&id, out))
}

pub fn serve_stdio(mut server: KnowledgeServer) -> Result<()> {
    let cov = server.kb_coverage();
    eprintln!(
        "kbkit {}: {} chunk(s), snapshot {}, retrieval {}",
        server.name,
        cov["chunks_searchable"],
        server.snapshot,
        if cov["vector_index"]["dense_retrieval_enabled"] == json!(true) { "hybrid" } else { "lexical-only" }
    );
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout();
    for line in stdin.lock().lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let response = match serde_json::from_str::<Value>(&line) {
            Ok(msg) => handle(&mut server, &msg),
            Err(e) => Some(error(&Value::Null, -32700, &format!("parse error: {e}"))),
        };
        if let Some(r) = response {
            stdout.write_all(r.to_string().as_bytes())?;
            stdout.write_all(b"\n")?;
            stdout.flush()?;
        }
    }
    Ok(())
}
