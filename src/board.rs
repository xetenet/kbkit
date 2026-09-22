use anyhow::{bail, Result};
use serde_json::{json, Map, Value};
use std::fs;
use std::path::{Path, PathBuf};

use crate::paths::{atomic_write, display_path, fmt_utc, now_utc, parse_utc, to_slash, today};

pub const BOARD_FILE: &str = "board.json";
pub const STATUSES: [&str; 9] = ["idea", "design", "planned", "building", "built", "committed", "live", "done", "blocked"];
pub const DEFAULT_TTL_MIN: i64 = 120;

pub struct Board {
    path: PathBuf,
    root: PathBuf,
    data: Value,
}

#[derive(Default, Clone, Copy)]
pub struct Fields<'a> {
    pub title: Option<&'a str>,
    pub note: Option<&'a str>,
    pub decision: Option<&'a str>,
    pub rec: Option<&'a str>,
}

fn same_path(a: &str, b: &str) -> bool {
    if cfg!(windows) { a.eq_ignore_ascii_case(b) } else { a == b }
}

fn normalize_path(root: &Path, p: &str) -> String {
    let slashed = display_path(Path::new(&p.replace('\\', "/")));
    let path = Path::new(&slashed);
    let rel = if path.is_absolute() {
        let base = display_path(root);
        match (slashed.get(..base.len()), slashed.get(base.len()..)) {
            (Some(head), Some(tail)) if same_path(head, &base) && tail.starts_with('/') => PathBuf::from(&tail[1..]),
            _ => path.to_path_buf(),
        }
    } else {
        path.to_path_buf()
    };
    let mut parts: Vec<String> = Vec::new();
    for c in rel.components() {
        match c {
            std::path::Component::Normal(s) => parts.push(s.to_string_lossy().to_string()),
            std::path::Component::ParentDir => {
                parts.pop();
            }
            _ => {}
        }
    }
    let joined = parts.join("/");
    if cfg!(windows) { joined.to_lowercase() } else { joined }
}

fn session_entry<'a>(sessions: &'a mut Map<String, Value>, session: &str) -> &'a mut Value {
    let s = sessions.entry(session.to_string()).or_insert(json!({ "name": session.to_uppercase(), "threads": [] }));
    if !s["threads"].is_array() {
        s["threads"] = json!([]);
    }
    s
}

impl Board {
    pub fn open(root: &Path) -> Result<Self> {
        let path = root.join(BOARD_FILE);
        let data = if path.exists() { serde_json::from_slice(&fs::read(&path)?)? } else { json!({ "sessions": {}, "claims": {}, "captures": [] }) };
        if !data.is_object() {
            bail!("{} is not a JSON object", path.display());
        }
        let mut data = data;
        for key in ["sessions", "claims"] {
            let v = data.as_object_mut().unwrap().entry(key).or_insert(json!({}));
            match v.as_object() {
                Some(o) => {
                    if let Some((k, _)) = o.iter().find(|(_, v)| !v.is_object()) {
                        bail!("{}: {key}.{k} is not a JSON object", path.display());
                    }
                }
                None => bail!("{}: {key} is not a JSON object", path.display()),
            }
        }
        if !data.as_object_mut().unwrap().entry("captures").or_insert(json!([])).is_array() {
            bail!("{}: captures is not a JSON array", path.display());
        }
        let root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
        let mut me = Board { path, root, data };
        me.prune_claims();
        Ok(me)
    }

    pub fn save(&mut self) -> Result<()> {
        self.data["updated_at"] = json!(now_utc());
        atomic_write(&self.path, &serde_json::to_vec_pretty(&self.data)?)
    }

    fn sessions(&mut self) -> &mut Map<String, Value> {
        if !self.data["sessions"].is_object() {
            self.data["sessions"] = json!({});
        }
        self.data["sessions"].as_object_mut().unwrap()
    }

    fn thread_mut(&mut self, session: &str, id: &str) -> Option<&mut Value> {
        self.data["sessions"].get_mut(session)?.get_mut("threads")?.as_array_mut()?.iter_mut().find(|t| t["id"] == json!(id))
    }

    pub fn upsert(&mut self, session: &str, id: &str, status: Option<&str>, f: &Fields) -> Result<Value> {
        if let Some(s) = status {
            if !STATUSES.contains(&s) {
                bail!("status must be one of {}", STATUSES.join(", "));
            }
        }
        let threads = session_entry(self.sessions(), session)["threads"].as_array_mut().unwrap();
        let t = match threads.iter_mut().find(|t| t["id"] == json!(id)) {
            Some(t) => t,
            None => {
                threads.push(json!({ "id": id, "title": f.title.unwrap_or(id), "status": status.unwrap_or("planned"), "note": f.note.unwrap_or(""), "decision": f.decision.unwrap_or(""), "recommendation": f.rec.unwrap_or(""), "updated_at": today() }));
                return Ok(threads.last().cloned().unwrap());
            }
        };
        let mut changed = false;
        if let Some(s) = status {
            if t["status"] != json!(s) {
                t["status"] = json!(s);
                changed = true;
            }
        }
        for (k, v) in [("title", f.title), ("note", f.note), ("decision", f.decision), ("recommendation", f.rec)] {
            if let Some(v) = v {
                if t[k] != json!(v) {
                    t[k] = json!(v);
                    changed = true;
                }
            }
        }
        if changed {
            t["updated_at"] = json!(today());
        }
        Ok(t.clone())
    }

    pub fn remove(&mut self, session: &str, id: &str) -> bool {
        match self.data["sessions"].get_mut(session).and_then(|s| s["threads"].as_array_mut()) {
            Some(threads) => {
                let before = threads.len();
                threads.retain(|t| t["id"] != json!(id));
                threads.len() != before
            }
            None => false,
        }
    }

    pub fn name_session(&mut self, session: &str, name: &str) {
        session_entry(self.sessions(), session)["name"] = json!(name);
    }

    fn prune_claims(&mut self) {
        if !self.data["claims"].is_object() {
            self.data["claims"] = json!({});
        }
        let now = chrono::Utc::now();
        let claims = self.data["claims"].as_object_mut().unwrap();
        let expired: Vec<String> = claims.iter().filter(|(_, c)| c["expires_at"].as_str().and_then(parse_utc).map(|t| now > t).unwrap_or(true)).map(|(k, _)| k.clone()).collect();
        for k in expired {
            claims.remove(&k);
        }
    }

    pub fn claim(&mut self, session: &str, paths: &[String], note: &str, ttl_min: i64) -> Result<Vec<(String, String, Vec<String>)>> {
        let mut norm: Vec<String> = paths.iter().map(|p| normalize_path(&self.root, p)).filter(|p| !p.is_empty()).collect();
        norm.sort();
        norm.dedup();
        if norm.is_empty() {
            bail!("no usable path to claim");
        }
        if ttl_min <= 0 {
            bail!("ttl {ttl_min} minutes would expire the claim before it is written; use 1 or more");
        }
        let mut conflicts = Vec::new();
        for (other, c) in self.data["claims"].as_object().unwrap() {
            if other == session {
                continue;
            }
            let theirs: Vec<String> = c["paths"].as_array().map(|a| a.iter().filter_map(|v| v.as_str().map(|s| s.to_string())).collect()).unwrap_or_default();
            let overlap: Vec<String> = norm.iter().filter(|p| theirs.contains(p)).cloned().collect();
            if !overlap.is_empty() {
                conflicts.push((other.clone(), c["note"].as_str().unwrap_or("").to_string(), overlap));
            }
        }
        let now = chrono::Utc::now();
        let ttl = chrono::Duration::try_minutes(ttl_min).and_then(|d| now.checked_add_signed(d));
        let expires = match ttl {
            Some(e) => e,
            None => bail!("ttl {ttl_min} minutes is out of range"),
        };
        self.data["claims"][session] = json!({ "paths": norm, "note": note, "claimed_at": fmt_utc(&now), "expires_at": fmt_utc(&expires) });
        Ok(conflicts)
    }

    pub fn release(&mut self, session: &str, paths: &[String]) {
        let root = self.root.clone();
        let claims = self.data["claims"].as_object_mut().unwrap();
        if paths.is_empty() {
            claims.remove(session);
            return;
        }
        let norm: Vec<String> = paths.iter().map(|p| normalize_path(&root, p)).collect();
        if let Some(c) = claims.get_mut(session) {
            let kept: Vec<Value> = c["paths"].as_array().map(|a| a.iter().filter(|v| !norm.contains(&v.as_str().unwrap_or("").to_string())).cloned().collect()).unwrap_or_default();
            if kept.is_empty() {
                claims.remove(session);
            } else {
                c["paths"] = json!(kept);
            }
        }
    }

    pub fn claims(&self) -> Vec<(String, Value)> {
        self.data["claims"].as_object().map(|o| o.iter().map(|(k, v)| (k.clone(), v.clone())).collect()).unwrap_or_default()
    }

    pub fn session_claims(&self, session: &str) -> Vec<String> {
        self.data["claims"][session]["paths"].as_array().map(|a| a.iter().filter_map(|v| v.as_str().map(|s| s.to_string())).collect()).unwrap_or_default()
    }

    pub fn has_session(&self, session: &str) -> bool {
        self.data["sessions"].get(session).is_some()
    }

    pub fn session_threads(&self, session: &str) -> Vec<Value> {
        self.data["sessions"][session]["threads"].as_array().cloned().unwrap_or_default()
    }

    pub fn inbox(&self) -> Vec<String> {
        let mut out = Vec::new();
        if let Some(sessions) = self.data["sessions"].as_object() {
            for (sk, s) in sessions {
                for t in s["threads"].as_array().unwrap_or(&vec![]) {
                    let unread: Vec<&Value> = t["responses"].as_array().map(|a| a.iter().filter(|r| r["seen"] != json!(true)).collect()).unwrap_or_default();
                    let chat = t["chat_requested"] == json!(true);
                    if !unread.is_empty() || chat {
                        out.push(format!("[{sk}] {} — {} ({}){}", t["id"].as_str().unwrap_or(""), t["title"].as_str().unwrap_or(""), t["status"].as_str().unwrap_or(""), if chat { "   *** CHAT REQUESTED ***" } else { "" }));
                        for r in unread {
                            out.push(format!("    > {}   ({})", r["text"].as_str().unwrap_or(""), r["ts"].as_str().unwrap_or("")));
                        }
                    }
                }
            }
        }
        for (i, c) in self.data["captures"].as_array().unwrap_or(&vec![]).iter().enumerate() {
            if c["handled"] != json!(true) {
                out.push(format!("[idea #{i}] {}   ({})  mark with: kb board idea-done {i}", c["text"].as_str().unwrap_or(""), c["ts"].as_str().unwrap_or("")));
            }
        }
        out
    }

    pub fn idea_done(&mut self, index: usize) -> bool {
        match self.data["captures"].as_array_mut().and_then(|a| a.get_mut(index)) {
            Some(c) => {
                c["handled"] = json!(true);
                true
            }
            None => false,
        }
    }

    pub fn reply(&mut self, session: &str, id: &str, text: &str) -> bool {
        let ts = now_utc();
        match self.thread_mut(session, id) {
            Some(t) => {
                let status = t["status"].clone();
                t["claude_response"] = json!({ "text": text, "ts": ts, "status_at": status });
                true
            }
            None => false,
        }
    }

    pub fn seen(&mut self, session: &str, id: &str) -> bool {
        match self.thread_mut(session, id) {
            Some(t) => {
                if let Some(rs) = t["responses"].as_array_mut() {
                    for r in rs {
                        r["seen"] = json!(true);
                    }
                }
                if let Some(o) = t.as_object_mut() {
                    o.remove("chat_requested");
                }
                true
            }
            None => false,
        }
    }

    pub fn show(&self) -> String {
        serde_json::to_string_pretty(&self.data).unwrap_or_default()
    }

    pub fn render_html(&self) -> String {
        let esc = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&#39;");
        let mut rows = String::new();
        if let Some(sessions) = self.data["sessions"].as_object() {
            for (sk, s) in sessions {
                for t in s["threads"].as_array().unwrap_or(&vec![]) {
                    let g = |k: &str| esc(t[k].as_str().unwrap_or(""));
                    let status = t["status"].as_str().filter(|s| STATUSES.contains(s)).unwrap_or("unknown");
                    rows.push_str(&format!("<tr><td>{}</td><td>{}</td><td class=\"s-{status}\">{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td></tr>\n", esc(sk), g("id"), esc(status), g("title"), g("note"), g("decision"), g("updated_at")));
                }
            }
        }
        let mut claims = String::new();
        for (sess, c) in self.claims() {
            let paths: Vec<String> = c["paths"].as_array().map(|a| a.iter().filter_map(|v| v.as_str().map(&esc)).collect()).unwrap_or_default();
            claims.push_str(&format!("<li><b>{}</b> until {}: {}</li>\n", esc(&sess), esc(c["expires_at"].as_str().unwrap_or("")), paths.join(", ")));
        }
        let style = [
            ":root{--bg:#fff;--fg:#111;--line:#ddd}",
            "@media(prefers-color-scheme:dark){:root:not([data-theme=light]){--bg:#111;--fg:#eee;--line:#333}}",
            ":root[data-theme=dark]{--bg:#111;--fg:#eee;--line:#333}",
            "body{font-family:system-ui,sans-serif;margin:0;padding:24px 16px;background:var(--bg);color:var(--fg)}",
            "table{border-collapse:collapse;width:100%}td,th{border-bottom:1px solid var(--line);padding:6px 8px;text-align:left;vertical-align:top;font-size:14px}",
            ".s-blocked{color:#b00}.s-done,.s-live{color:#070}.s-building{color:#850}",
        ]
        .concat();
        format!(
            "<!doctype html><html><head><meta charset=\"utf-8\"><title>Board</title><style>{style}</style></head><body><h1>Board</h1><p>{} · updated {}</p><table><thead><tr><th>session</th><th>id</th><th>status</th><th>title</th><th>note</th><th>decision</th><th>updated</th></tr></thead><tbody>{rows}</tbody></table><h2>Claims</h2><ul>{claims}</ul></body></html>",
            esc(&to_slash(&self.root)),
            esc(self.data["updated_at"].as_str().unwrap_or(""))
        )
    }
}
