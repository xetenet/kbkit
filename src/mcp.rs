use anyhow::Result;
use serde_json::{json, Value};
use std::io::{BufRead, Write};

use crate::service::{KnowledgeServer, PROTOCOL_VERSIONS};

pub const MAX_LINE_BYTES: usize = 4 * 1024 * 1024;

fn error(id: &Value, code: i64, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

fn result(id: &Value, value: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": value })
}

pub fn handle(server: &KnowledgeServer, msg: &Value) -> Option<Value> {
    let id = msg.get("id").cloned().unwrap_or(Value::Null);
    let method = msg.get("method").and_then(|m| m.as_str());
    let params = msg.get("params").cloned().unwrap_or(json!({}));
    if id.is_null() {
        return None;
    }
    let method = match method {
        Some(m) if !m.is_empty() => m,
        _ => return Some(error(&id, -32600, "invalid request: no method")),
    };
    let out = match method {
        "initialize" => {
            let requested = params.get("protocolVersion").and_then(|v| v.as_str()).unwrap_or("");
            let version = if PROTOCOL_VERSIONS.contains(&requested) { requested } else { PROTOCOL_VERSIONS[0] };
            json!({
                "protocolVersion": version,
                "capabilities": { "tools": { "listChanged": false } },
                "serverInfo": { "name": server.name, "version": env!("CARGO_PKG_VERSION") },
                "instructions": "Read-only access to a kbkit knowledge base. Every tool returns source text verbatim with provenance and never summarises; read each response's notes before answering.",
            })
        }
        "ping" => json!({}),
        "tools/list" => json!({ "tools": server.tool_json() }),
        "tools/call" => {
            let name = params.get("name").and_then(|n| n.as_str()).unwrap_or("");
            if !server.tool_names().iter().any(|n| n == name) {
                return Some(error(&id, -32602, &format!("unknown tool {:?}", name.chars().take(80).collect::<String>())));
            }
            let args = params.get("arguments").cloned().unwrap_or(json!({}));
            match server.call(name, &args) {
                Ok(v) => json!({ "content": [{ "type": "text", "text": v.to_string() }], "structuredContent": v, "isError": false }),
                Err(e) => json!({ "content": [{ "type": "text", "text": e.to_string() }], "isError": true }),
            }
        }
        other => return Some(error(&id, -32601, &format!("method not found: {}", other.chars().take(80).collect::<String>()))),
    };
    Some(result(&id, out))
}

pub fn respond_line(server: &KnowledgeServer, text: &str) -> Option<Value> {
    if text.trim().is_empty() {
        return None;
    }
    match serde_json::from_str::<Value>(text) {
        Ok(msg) if msg.is_array() => Some(error(&Value::Null, -32600, "batch requests are not supported; send one request per line")),
        Ok(msg) if !msg.is_object() => Some(error(&Value::Null, -32600, "a request must be a JSON object")),
        Ok(msg) => handle(server, &msg),
        Err(e) => Some(error(&Value::Null, -32700, &format!("parse error: {e}"))),
    }
}

pub fn serve_stdio(server: &KnowledgeServer) -> Result<()> {
    let cov = server.kb_coverage();
    eprintln!("kbkit {}: {} chunk(s), snapshot {}, retrieval {}", server.name, cov["chunks_searchable"], server.snapshot, if cov["vector_index"]["dense_retrieval_enabled"] == json!(true) { "hybrid" } else { "lexical-only" });
    let stdin = std::io::stdin();
    let mut reader = stdin.lock();
    let mut stdout = std::io::stdout();
    let mut line: Vec<u8> = Vec::new();
    loop {
        line.clear();
        let n = std::io::Read::take(std::io::Read::by_ref(&mut reader), MAX_LINE_BYTES as u64 + 1).read_until(b'\n', &mut line)?;
        if n == 0 {
            break;
        }
        if line.len() > MAX_LINE_BYTES && !line.ends_with(b"\n") {
            let mut rest: Vec<u8> = Vec::new();
            loop {
                rest.clear();
                let m = std::io::Read::take(std::io::Read::by_ref(&mut reader), 1 << 20).read_until(b'\n', &mut rest)?;
                if m == 0 || rest.ends_with(b"\n") {
                    break;
                }
            }
            let r = error(&Value::Null, -32600, "request exceeds 4 MiB");
            writeln!(stdout, "{r}")?;
            stdout.flush()?;
            continue;
        }
        let text = String::from_utf8_lossy(&line);
        if let Some(r) = respond_line(server, &text) {
            writeln!(stdout, "{r}")?;
            stdout.flush()?;
        }
    }
    Ok(())
}
